//! Owner-only creation and tightening of BetterIndex's own state files.
//!
//! Permissions are only ever tightened, and only on objects that are owned by the current user and
//! are neither symlinks nor files with further hard links. Shared directories are never touched.

use anyhow::{Context, Result, bail};
use std::ffi::{CString, OsString};
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Name of the directory that belongs to BetterIndex alone (see `Config::resolved_data_dir`).
const APP_DIR_NAME: &str = "BetterIndex";

const NOT_PRIVATE_FILE: u32 = 0o177;
const NOT_PRIVATE_DIR: u32 = 0o077;

/// For reopening an object that was checked by path: if it was swapped meanwhile, neither follow a
/// symlink nor block on a FIFO.
const REOPEN_FLAGS: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK;

pub(crate) fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

fn same_object(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino(), a.file_type(), a.uid()) == (b.dev(), b.ino(), b.file_type(), b.uid())
}

fn lstat(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Failed to inspect {}", path.display())),
    }
}

fn require_own_regular_file(path: &Path, meta: &Metadata) -> Result<()> {
    if !meta.is_file() || meta.uid() != current_uid() {
        bail!(
            "Refusing to use {}: not a regular file owned by the current user",
            path.display()
        );
    }
    Ok(())
}

/// A file that is written in place must not have another name elsewhere.
fn require_own_file(path: &Path, meta: &Metadata) -> Result<()> {
    require_own_regular_file(path, meta)?;
    if meta.nlink() > 1 {
        bail!(
            "Refusing to use {}: it has more than one hard link",
            path.display()
        );
    }
    Ok(())
}

/// Tighten an open file or directory, provided it still is the object described by `expected`.
fn tighten_open(file: &File, path: &Path, expected: &Metadata, excess: u32) -> Result<()> {
    let meta = file.metadata()?;
    if !same_object(&meta, expected) {
        bail!("{} was replaced while it was being opened", path.display());
    }
    if meta.is_file() {
        require_own_file(path, &meta)?;
    }
    if meta.mode() & excess != 0 {
        file.set_permissions(Permissions::from_mode(meta.mode() & 0o777 & !excess))
            .with_context(|| format!("Failed to restrict permissions of {}", path.display()))?;
    }
    Ok(())
}

/// Change the mode of `path` without opening it and without following a symlink, provided it still is
/// the object described by `expected`.
fn chmod_nofollow(path: &Path, expected: &Metadata, mode: u32) -> Result<()> {
    let c_path = CString::new(path.as_os_str().as_bytes())?;
    let check = || match lstat(path)? {
        Some(now) if same_object(&now, expected) => Ok(()),
        _ => bail!("{} was replaced while it was being checked", path.display()),
    };
    check()?;
    // SAFETY: `c_path` is a valid NUL-terminated string for the duration of the call.
    let rc = unsafe {
        libc::fchmodat(
            libc::AT_FDCWD,
            c_path.as_ptr(),
            mode as libc::mode_t,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("Failed to restrict permissions of {}", path.display()));
    }
    check()
}

/// Create `dir` with mode 0700 if it is missing. An existing directory is only tightened when it is
/// BetterIndex's dedicated directory; any other one may be shared and keeps its mode.
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    // Dropping a trailing slash keeps lstat from following a symlink.
    let dir: PathBuf = dir.components().collect();
    if dir.as_os_str().is_empty() {
        return Ok(());
    }
    if lstat(&dir)?.is_none() {
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create {}", parent.display()))?;
        }
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("Failed to create {}", dir.display())),
        }
    }

    let meta = fs::symlink_metadata(&dir)?;
    if !dir.is_dir() {
        bail!("{} is not a directory", dir.display());
    }
    if meta.is_dir()
        && meta.uid() == current_uid()
        && meta.mode() & NOT_PRIVATE_DIR != 0
        && dir.file_name().is_some_and(|n| n == APP_DIR_NAME)
    {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(REOPEN_FLAGS | libc::O_DIRECTORY)
            .open(&dir)?;
        tighten_open(&file, &dir, &meta, NOT_PRIVATE_DIR)?;
    }
    Ok(())
}

/// Open a file for reading and writing without truncating it, creating it with mode 0600 or
/// tightening it. Symlinks, hard-linked and special files and files of other users are refused.
pub fn open_private_file(path: &Path) -> Result<File> {
    if lstat(path)?.is_none() {
        let created = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true) // never follows a symlink
            .mode(0o600)
            .open(path);
        match created {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            other => {
                return other.with_context(|| format!("Failed to create {}", path.display()));
            }
        }
    }
    let meta = fs::symlink_metadata(path)?;
    require_own_file(path, &meta)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(REOPEN_FLAGS)
        .open(path)
        .with_context(|| format!("Failed to open {}", path.display()))?;
    tighten_open(&file, path, &meta, NOT_PRIVATE_FILE)?;
    Ok(file)
}

/// Tighten a file if it exists, is a regular file with a single link and is ours; otherwise leave it
/// alone.
pub fn tighten_existing_file(path: &Path) -> Result<()> {
    match lstat(path)? {
        Some(meta)
            if meta.is_file()
                && meta.uid() == current_uid()
                && meta.nlink() == 1
                && meta.mode() & NOT_PRIVATE_FILE != 0 =>
        {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(REOPEN_FLAGS)
                .open(path)?;
            tighten_open(&file, path, &meta, NOT_PRIVATE_FILE)
        }
        _ => Ok(()),
    }
}

/// Replace the contents of a private file in place and return the written file.
pub fn write_private_file(path: &Path, contents: &[u8]) -> Result<File> {
    let mut file = open_private_file(path)?;
    file.set_len(0)?;
    file.write_all(contents)?;
    Ok(file)
}

/// Atomically replace a private file, so that concurrent readers never see it half-written.
/// Further hard links to the old file are left with the old contents.
pub fn replace_private_file(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(meta) = lstat(path)? {
        require_own_regular_file(path, &meta)?;
    }
    let (mut file, tmp) = create_temp_beside(path)?;
    let result = file
        .write_all(contents)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.with_context(|| format!("Failed to write {}", path.display()))
}

/// Create a new 0600 file next to `path` under a name that is not in use.
fn create_temp_beside(path: &Path) -> Result<(File, PathBuf)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let file_name = path.file_name().context("Missing file name")?;
    let mut attempts = 0;
    loop {
        attempts += 1;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".{}.{nanos}.{unique}.tmp", std::process::id()));
        let tmp = path.with_file_name(tmp_name);
        let created = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp);
        match created {
            Ok(file) => return Ok((file, tmp)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && attempts < 16 => {}
            Err(e) => return Err(e).with_context(|| format!("Failed to create {}", tmp.display())),
        }
    }
}

/// Create the SQLite database file with mode 0600, or tighten it and its side files. SQLite gives new
/// WAL and SHM files the mode of the database.
///
/// Existing files are changed by path: closing a descriptor of a database that is open elsewhere in
/// this process would release SQLite's POSIX locks.
pub fn prepare_db_files(db_path: &Path) -> Result<()> {
    if lstat(db_path)?.is_none() {
        let created = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(db_path);
        if let Err(e) = created
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(e).with_context(|| format!("Failed to create {}", db_path.display()));
        }
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = db_path.as_os_str().to_owned();
        name.push(suffix);
        let path = PathBuf::from(name);
        let Some(meta) = lstat(&path)? else {
            continue;
        };
        require_own_file(&path, &meta)?;
        if meta.mode() & NOT_PRIVATE_FILE != 0 {
            chmod_nofollow(&path, &meta, meta.mode() & 0o777 & !NOT_PRIVATE_FILE)?;
        }
    }
    Ok(())
}

/// The socket at `path`, if any. Anything other than our own socket is an error, not a stale socket.
pub fn own_socket(path: &Path) -> Result<Option<Metadata>> {
    match lstat(path)? {
        Some(meta) if !meta.file_type().is_socket() || meta.uid() != current_uid() => bail!(
            "Refusing to replace {}: not a socket owned by the current user",
            path.display()
        ),
        other => Ok(other),
    }
}

/// Restrict a freshly bound socket to its owner.
pub fn restrict_socket(path: &Path, bound: &Metadata) -> Result<()> {
    chmod_nofollow(path, bound, 0o600)
}

/// Remove `path` if it still names the object described by `expected`.
pub fn remove_if_same(path: &Path, expected: &Metadata) -> Result<()> {
    match lstat(path)? {
        Some(now) if same_object(&now, expected) => {
            fs::remove_file(path).with_context(|| format!("Failed to remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Removes a runtime file (socket or PID file) created by this instance when dropped. Whatever has
/// taken its place meanwhile is left alone.
///
/// The creator must keep the object open until then, so that its inode number cannot be reused.
pub struct RuntimeFileGuard {
    path: PathBuf,
    created: Metadata,
}

impl RuntimeFileGuard {
    pub fn new(path: &Path, created: Metadata) -> Self {
        Self {
            path: path.to_path_buf(),
            created,
        }
    }
}

impl Drop for RuntimeFileGuard {
    fn drop(&mut self) {
        if let Err(e) = remove_if_same(&self.path, &self.created) {
            tracing::warn!("Could not clean up: {e:#}");
        }
    }
}

use crate::config::expand_tilde;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

fn resolve_existing_path(raw: &str) -> Result<PathBuf> {
    let expanded = expand_tilde(Path::new(raw.trim()));
    if !expanded.exists() {
        bail!("Path does not exist: {}", expanded.display());
    }
    let abs = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()?.join(expanded)
    };
    Ok(abs)
}

/// Convert a local filesystem path into a properly percent-encoded `file://` URI
/// suitable for Freedesktop D-Bus (`org.freedesktop.FileManager1.ShowItems`).
pub fn path_to_file_uri(path: &Path) -> String {
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut uri = String::from("file://");
    for &b in bytes {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                uri.push(b as char);
            }
            _ => {
                uri.push_str(&format!("%{b:02X}"));
            }
        }
    }
    uri
}

/// Open a file or folder with the OS default application (or a specific application name).
pub fn open_file(path: &str, app: Option<&str>) -> Result<String> {
    let abs = resolve_existing_path(path)?;

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("/usr/bin/open");
        if let Some(app_name) = app.map(str::trim).filter(|s| !s.is_empty()) {
            cmd.arg("-a").arg(app_name);
        }
        cmd.arg(&abs);

        let output = cmd.output().context("Failed to execute /usr/bin/open")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("Failed to open '{}': {}", abs.display(), stderr.trim());
        }
        Ok(abs.to_string_lossy().to_string())
    }

    #[cfg(not(target_os = "macos"))]
    {
        use std::process::Stdio;

        if let Some(app_name) = app.map(str::trim).filter(|s| !s.is_empty()) {
            // Try direct binary execution first (e.g. `code`, `cursor`, `evince`, `libreoffice`),
            // then fall back to `gtk-launch` for `.desktop` application IDs.
            let direct = Command::new(app_name)
                .arg(&abs)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if direct.is_ok() {
                return Ok(abs.to_string_lossy().to_string());
            }

            let gtk_launch = Command::new("gtk-launch")
                .arg(app_name)
                .arg(&abs)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if gtk_launch.is_ok() {
                return Ok(abs.to_string_lossy().to_string());
            }

            bail!(
                "Failed to open '{}' with application '{}': binary or .desktop entry not found",
                abs.display(),
                app_name
            );
        }

        // Default opener: `xdg-open` (detached stdio so GUI apps never hang IPC), fallback to `gio open`
        let xdg = Command::new("xdg-open")
            .arg(&abs)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if xdg.is_ok() {
            return Ok(abs.to_string_lossy().to_string());
        }

        Command::new("gio")
            .arg("open")
            .arg(&abs)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| {
                format!(
                    "Failed to open '{}' via xdg-open or gio open",
                    abs.display()
                )
            })?;

        Ok(abs.to_string_lossy().to_string())
    }
}

/// Reveal and select a file or folder in the OS file manager
/// (macOS Finder `open -R` / Linux Freedesktop `FileManager1.ShowItems` for Nautilus, Dolphin, Nemo, etc.).
pub fn reveal_in_finder(path: &str) -> Result<String> {
    let abs = resolve_existing_path(path)?;

    #[cfg(target_os = "macos")]
    {
        let output = Command::new("/usr/bin/open")
            .arg("-R")
            .arg(&abs)
            .output()
            .context("Failed to execute /usr/bin/open -R")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!(
                "Failed to reveal '{}' in Finder: {}",
                abs.display(),
                stderr.trim()
            );
        }
        Ok(abs.to_string_lossy().to_string())
    }

    #[cfg(not(target_os = "macos"))]
    {
        use std::process::Stdio;

        let uri = path_to_file_uri(&abs);
        // Escape single quotes inside GVariant string array literal
        let escaped_uri = uri.replace('\'', "\\'");
        let gvariant_uris = format!("['{escaped_uri}']");

        // 1. Standard Freedesktop D-Bus FileManager1.ShowItems (works with Ubuntu Files/Nautilus, Dolphin, Nemo, Thunar)
        if let Ok(out) = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--timeout",
                "3",
                "--dest",
                "org.freedesktop.FileManager1",
                "--object-path",
                "/org/freedesktop/FileManager1",
                "--method",
                "org.freedesktop.FileManager1.ShowItems",
                &gvariant_uris,
                "",
            ])
            .stdin(Stdio::null())
            .output()
        {
            if out.status.success() {
                return Ok(abs.to_string_lossy().to_string());
            }
        }

        // 2. Direct file manager `--select` fallback (Nautilus / Dolphin / Nemo)
        for fm in ["nautilus", "dolphin", "nemo"] {
            if Command::new(fm)
                .arg("--select")
                .arg(&abs)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(abs.to_string_lossy().to_string());
            }
        }

        // 3. Final fallback: open the parent directory with xdg-open
        let target_dir = if abs.is_dir() {
            abs.clone()
        } else {
            abs.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| abs.clone())
        };
        Command::new("xdg-open")
            .arg(&target_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| {
                format!(
                    "Failed to reveal '{}' in file manager (gdbus / nautilus / xdg-open unavailable)",
                    abs.display()
                )
            })?;

        Ok(abs.to_string_lossy().to_string())
    }
}

/// Open a terminal window at the given directory (or the parent directory if a file path is provided).
pub fn open_in_terminal(path: &str) -> Result<String> {
    let abs = resolve_existing_path(path)?;
    let target_dir = if abs.is_dir() {
        abs
    } else {
        abs.parent().map(Path::to_path_buf).unwrap_or(abs)
    };

    #[cfg(target_os = "macos")]
    {
        let output = Command::new("/usr/bin/open")
            .arg("-a")
            .arg("Terminal")
            .arg(&target_dir)
            .output()
            .context("Failed to open Terminal")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!(
                "Failed to open Terminal at '{}': {}",
                target_dir.display(),
                stderr.trim()
            );
        }
        Ok(target_dir.to_string_lossy().to_string())
    }

    #[cfg(not(target_os = "macos"))]
    {
        use std::process::Stdio;

        // 1. Respect user's explicit $TERMINAL environment variable first
        if let Ok(user_term) = std::env::var("TERMINAL") {
            let trimmed = user_term.trim();
            if !trimmed.is_empty()
                && Command::new(trimmed)
                    .current_dir(&target_dir)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .is_ok()
            {
                return Ok(target_dir.to_string_lossy().to_string());
            }
        }

        // 2. Terminals that support explicit working-directory flags (important for single-instance daemonized terminals)
        let dir_str = target_dir.to_string_lossy().to_string();
        let explicit_dir_candidates: &[(&str, &[&str])] = &[
            ("gnome-terminal", &["--working-directory", &dir_str]),
            ("ptyxis", &["--working-directory", &dir_str]),
            ("kgx", &["--working-directory", &dir_str]),
            ("konsole", &["--workdir", &dir_str]),
            ("xfce4-terminal", &["--working-directory", &dir_str]),
            ("tilix", &["--working-directory", &dir_str]),
            ("kitty", &["--directory", &dir_str]),
            ("alacritty", &["--working-directory", &dir_str]),
            ("wezterm", &["start", "--cwd", &dir_str]),
        ];

        for (bin, args) in explicit_dir_candidates {
            if Command::new(bin)
                .args(*args)
                .current_dir(&target_dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(dir_str);
            }
        }

        // 3. Generic Debian/Ubuntu `x-terminal-emulator` or classic fallbacks inheriting cwd
        for bin in ["x-terminal-emulator", "foot", "terminator", "xterm"] {
            if Command::new(bin)
                .current_dir(&target_dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(dir_str);
            }
        }

        bail!(
            "No supported terminal emulator found to open '{}'. Set $TERMINAL or install gnome-terminal / ptyxis.",
            target_dir.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_to_file_uri_encodes_spaces_and_hangul() {
        let p = Path::new("/home/user/내 문서/report #1 (final).pdf");
        let uri = path_to_file_uri(p);
        assert!(uri.starts_with("file:///home/user/"));
        assert!(uri.contains("%20"));
        assert!(uri.contains("%23"));
        assert!(!uri.contains(' '));
        assert!(!uri.contains('#'));
    }
}

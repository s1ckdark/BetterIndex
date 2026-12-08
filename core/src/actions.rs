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

/// Open a file or folder with macOS default application (or a specific application name).
pub fn open_file(path: &str, app: Option<&str>) -> Result<String> {
    let abs = resolve_existing_path(path)?;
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

/// Reveal and select a file or folder in macOS Finder (`open -R`).
pub fn reveal_in_finder(path: &str) -> Result<String> {
    let abs = resolve_existing_path(path)?;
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

/// Open Terminal.app at the given directory (or the parent directory if a file path is provided).
pub fn open_in_terminal(path: &str) -> Result<String> {
    let abs = resolve_existing_path(path)?;
    let target_dir = if abs.is_dir() {
        abs
    } else {
        abs.parent()
            .map(Path::to_path_buf)
            .unwrap_or(abs)
    };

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

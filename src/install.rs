use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const EXTENSION_UUID: &str = "clipguard@markoman";

const METADATA_JSON: &str = include_str!("../extension/clipguard@markoman/metadata.json");
const EXTENSION_JS: &str = include_str!("../extension/clipguard@markoman/extension.js");
const STYLESHEET_CSS: &str = include_str!("../extension/clipguard@markoman/stylesheet.css");
const GHOSTTY_CONF: &str = include_str!("../configs/ghostty-clipboard.conf");
const GHOSTTY_MARKER: &str = "ClipGuard: Unified Clipboard Config";

pub fn extension_dir() -> Result<PathBuf> {
    let data = dirs::data_dir().context("could not resolve XDG_DATA_HOME / ~/.local/share")?;
    Ok(data.join("gnome-shell/extensions").join(EXTENSION_UUID))
}

pub fn ghostty_config_path() -> Result<PathBuf> {
    let cfg = dirs::config_dir().context("could not resolve XDG_CONFIG_HOME / ~/.config")?;
    Ok(cfg.join("ghostty/config"))
}

pub fn install_extension() -> Result<()> {
    let dst = extension_dir()?;
    install_extension_to(&dst)?;

    match Command::new("gnome-extensions")
        .args(["info", EXTENSION_UUID])
        .output()
    {
        Ok(out) if out.status.success() => {
            let enable = Command::new("gnome-extensions")
                .args(["enable", EXTENSION_UUID])
                .status();
            if matches!(enable, Ok(s) if s.success()) {
                println!("Enabled {EXTENSION_UUID}.");
            } else {
                println!("Installed {EXTENSION_UUID}. Enable it with: gnome-extensions enable {EXTENSION_UUID}");
            }
        }
        _ => {
            println!("Installed {EXTENSION_UUID} to {}", dst.display());
            println!(
                "Note: On GNOME Wayland, log out and log back in once so GNOME Shell discovers the new extension, then run:\n  gnome-extensions enable {EXTENSION_UUID}"
            );
        }
    }
    Ok(())
}

pub fn install_extension_to(dst: &Path) -> Result<()> {
    fs::create_dir_all(dst).with_context(|| format!("failed to create {}", dst.display()))?;
    fs::write(dst.join("metadata.json"), METADATA_JSON)?;
    fs::write(dst.join("extension.js"), EXTENSION_JS)?;
    fs::write(dst.join("stylesheet.css"), STYLESHEET_CSS)?;
    Ok(())
}

pub fn uninstall_extension() -> Result<()> {
    let _ = Command::new("gnome-extensions")
        .args(["disable", EXTENSION_UUID])
        .status();
    let dst = extension_dir()?;
    if dst.exists() {
        fs::remove_dir_all(&dst)
            .with_context(|| format!("failed to remove {}", dst.display()))?;
        println!("Removed {}", dst.display());
    } else {
        println!("Extension not installed at {}", dst.display());
    }
    Ok(())
}

pub fn install_ghostty_config() -> Result<()> {
    let path = ghostty_config_path()?;
    let applied = apply_ghostty_config(&path)?;
    if applied {
        println!("Appended ClipGuard unified clipboard settings to {}", path.display());
        println!("Reload Ghostty with Ctrl+Shift+, (or restart Ghostty).");
    } else {
        println!("Ghostty config already contains ClipGuard block: {}", path.display());
    }
    Ok(())
}

pub fn apply_ghostty_config(path: &Path) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let existing = if path.exists() {
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        if content.contains(GHOSTTY_MARKER) {
            return Ok(false);
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let backup = path.with_extension(format!("bak.{ts}"));
        fs::copy(path, &backup)
            .with_context(|| format!("failed to back up to {}", backup.display()))?;
        println!("Backed up existing Ghostty config to {}", backup.display());
        content
    } else {
        String::new()
    };

    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    if !updated.is_empty() {
        updated.push('\n');
    }
    updated.push_str(GHOSTTY_CONF);
    fs::write(path, updated).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_embedded_extension_files() {
        let dir = std::env::temp_dir().join(format!(
            "clipguard-test-ext-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        install_extension_to(&dir).unwrap();
        assert!(dir.join("metadata.json").exists());
        assert!(dir.join("extension.js").exists());
        assert!(dir.join("stylesheet.css").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ghostty_config_install_is_idempotent() {
        let dir = std::env::temp_dir().join(format!(
            "clipguard-test-ghostty-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cfg = dir.join("config");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&cfg, "font-size = 13\n").unwrap();

        assert!(apply_ghostty_config(&cfg).unwrap());
        assert!(!apply_ghostty_config(&cfg).unwrap());

        let content = fs::read_to_string(&cfg).unwrap();
        assert!(content.contains("font-size = 13"));
        assert!(content.contains("copy-on-select = both"));
        let _ = fs::remove_dir_all(&dir);
    }
}

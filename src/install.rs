use anyhow::{Context, Result};
use clap::ValueEnum;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const EXTENSION_UUID: &str = "clipguard@markoman";

const METADATA_JSON: &str = include_str!("../extension/clipguard@markoman/metadata.json");
const EXTENSION_JS: &str = include_str!("../extension/clipguard@markoman/extension.js");
const STYLESHEET_CSS: &str = include_str!("../extension/clipguard@markoman/stylesheet.css");

const BLOCK_BEGIN: &str = "# === ClipGuard: BEGIN ===";
const BLOCK_END: &str = "# === ClipGuard: END ===";
const LEGACY_MARKER: &str = "ClipGuard: Unified Clipboard Config";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum RightClickAction {
    #[default]
    ContextMenu,
    Paste,
    Copy,
    CopyOrPaste,
    Ignore,
}

impl fmt::Display for RightClickAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ContextMenu => write!(f, "context-menu"),
            Self::Paste => write!(f, "paste"),
            Self::Copy => write!(f, "copy"),
            Self::CopyOrPaste => write!(f, "copy-or-paste"),
            Self::Ignore => write!(f, "ignore"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum MiddleClickAction {
    #[default]
    ClipboardPaste,
    PrimaryPaste,
    Ignore,
}

impl fmt::Display for MiddleClickAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClipboardPaste => write!(f, "clipboard-paste"),
            Self::PrimaryPaste => write!(f, "primary-paste"),
            Self::Ignore => write!(f, "ignore"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum CopyOnSelect {
    #[default]
    Both,
    Clipboard,
    Primary,
    None,
}

impl fmt::Display for CopyOnSelect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Both => write!(f, "both"),
            Self::Clipboard => write!(f, "clipboard"),
            Self::Primary => write!(f, "primary"),
            Self::None => write!(f, "none"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GhosttyOptions {
    pub copy_on_select: CopyOnSelect,
    pub right_click: RightClickAction,
    pub middle_click: MiddleClickAction,
}

impl GhosttyOptions {
    pub fn render_block(&self) -> String {
        format!(
            "{BLOCK_BEGIN}\n\
             # Managed by clipguard (`clipguard install --ghostty ...` to reconfigure)\n\
             copy-on-select = {copy_on_select}\n\
             mouse-shift-capture = never\n\
             right-click-action = {right_click}\n\
             middle-click-action = {middle_click}\n\
             keybind = shift+insert=paste_from_clipboard\n\
             keybind = ctrl+shift+v=paste_from_clipboard\n\
             keybind = ctrl+shift+c=copy_to_clipboard:mixed\n\
             keybind = ctrl+insert=copy_to_clipboard:mixed\n\
             clipboard-write = allow\n\
             clipboard-read = ask\n\
             clipboard-trim-trailing-spaces = true\n\
             clipboard-paste-protection = true\n\
             clipboard-paste-bracketed-safe = true\n\
             {BLOCK_END}\n",
            copy_on_select = self.copy_on_select,
            right_click = self.right_click,
            middle_click = self.middle_click,
        )
    }
}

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
                println!(
                    "Installed {EXTENSION_UUID}. Enable it with: gnome-extensions enable {EXTENSION_UUID}"
                );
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

pub fn install_ghostty_config(opts: GhosttyOptions) -> Result<()> {
    let path = ghostty_config_path()?;
    let changed = apply_ghostty_config(&path, opts)?;
    if changed {
        println!(
            "Applied ClipGuard settings to {} (copy-on-select={}, right-click={}, middle-click={})",
            path.display(),
            opts.copy_on_select,
            opts.right_click,
            opts.middle_click
        );
        println!("Reload Ghostty with Ctrl+Shift+, (or restart Ghostty).");
    } else {
        println!("Ghostty config already up to date: {}", path.display());
    }
    Ok(())
}

pub fn apply_ghostty_config(path: &Path, opts: GhosttyOptions) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let block = opts.render_block();

    if !path.exists() {
        fs::write(path, &block).with_context(|| format!("failed to write {}", path.display()))?;
        return Ok(true);
    }

    let existing =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;

    let updated = if let (Some(start), Some(end)) =
        (existing.find(BLOCK_BEGIN), existing.find(BLOCK_END))
    {
        let after_end = end + BLOCK_END.len();
        let after_end = existing[after_end..]
            .strip_prefix('\n')
            .map(|_| after_end + 1)
            .unwrap_or(after_end);
        let mut out = String::with_capacity(existing.len() + block.len());
        out.push_str(&existing[..start]);
        out.push_str(&block);
        out.push_str(&existing[after_end..]);
        out
    } else if existing.contains(LEGACY_MARKER) {
        return Ok(false);
    } else {
        let mut out = existing.clone();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&block);
        out
    };

    if updated == existing {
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

    fs::write(path, updated).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_embedded_extension_files() {
        let dir = std::env::temp_dir().join(format!("clipguard-test-ext-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        install_extension_to(&dir).unwrap();
        assert!(dir.join("metadata.json").exists());
        assert!(dir.join("extension.js").exists());
        assert!(dir.join("stylesheet.css").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ghostty_config_install_and_reconfigure() {
        let dir =
            std::env::temp_dir().join(format!("clipguard-test-ghostty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cfg = dir.join("config");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&cfg, "font-size = 13\n").unwrap();

        let defaults = GhosttyOptions::default();
        assert!(apply_ghostty_config(&cfg, defaults).unwrap());
        assert!(!apply_ghostty_config(&cfg, defaults).unwrap());

        let content = fs::read_to_string(&cfg).unwrap();
        assert!(content.contains("font-size = 13"));
        assert!(content.contains("right-click-action = context-menu"));
        assert!(content.contains("middle-click-action = clipboard-paste"));

        // Reconfigure in-place with custom user options
        let custom = GhosttyOptions {
            copy_on_select: CopyOnSelect::Clipboard,
            right_click: RightClickAction::Ignore,
            middle_click: MiddleClickAction::Ignore,
        };
        assert!(apply_ghostty_config(&cfg, custom).unwrap());
        let updated = fs::read_to_string(&cfg).unwrap();
        assert!(updated.contains("font-size = 13"));
        assert!(updated.contains("copy-on-select = clipboard"));
        assert!(updated.contains("right-click-action = ignore"));
        assert!(updated.contains("middle-click-action = ignore"));
        assert_eq!(updated.matches(BLOCK_BEGIN).count(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}

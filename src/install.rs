use anyhow::{Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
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

pub fn ghostty_config_paths() -> Result<[PathBuf; 2]> {
    let cfg = dirs::config_dir().context("could not resolve XDG_CONFIG_HOME / ~/.config")?;
    Ok([cfg.join("ghostty/config"), cfg.join("ghostty/config.ghostty")])
}

pub fn ghostty_config_path() -> Result<PathBuf> {
    let [legacy, preferred] = ghostty_config_paths()?;
    if preferred.exists() {
        Ok(preferred)
    } else {
        Ok(legacy)
    }
}

pub fn terminator_config_path() -> Result<PathBuf> {
    let cfg = dirs::config_dir().context("could not resolve XDG_CONFIG_HOME / ~/.config")?;
    Ok(cfg.join("terminator/config"))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct ClipGuardConfig {
    #[serde(default)]
    mirror: bool,
}

pub fn clipguard_config_path() -> Result<PathBuf> {
    let cfg = dirs::config_dir().context("could not resolve XDG_CONFIG_HOME / ~/.config")?;
    Ok(cfg.join("clipguard/config.json"))
}

pub fn read_mirror_config_at(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    serde_json::from_str::<ClipGuardConfig>(&raw)
        .map(|c| c.mirror)
        .unwrap_or(false)
}

pub fn write_mirror_config_at(path: &Path, enabled: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(&ClipGuardConfig { mirror: enabled })?;
    fs::write(path, format!("{json}\n"))
        .with_context(|| format!("failed to write {}", path.display()))
}

pub fn read_mirror_config() -> bool {
    clipguard_config_path()
        .map(|p| read_mirror_config_at(&p))
        .unwrap_or(false)
}

pub fn write_mirror_config(enabled: bool) -> Result<PathBuf> {
    let path = clipguard_config_path()?;
    write_mirror_config_at(&path, enabled)?;
    Ok(path)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum ShellTarget {
    /// Detect from $SHELL (defaults to bash)
    #[default]
    Auto,
    Bash,
    Zsh,
    Fish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedShell {
    Bash,
    Zsh,
    Fish,
}

impl fmt::Display for ResolvedShell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bash => write!(f, "bash"),
            Self::Zsh => write!(f, "zsh"),
            Self::Fish => write!(f, "fish"),
        }
    }
}

impl ShellTarget {
    pub fn resolve(self) -> ResolvedShell {
        match self {
            Self::Bash => ResolvedShell::Bash,
            Self::Zsh => ResolvedShell::Zsh,
            Self::Fish => ResolvedShell::Fish,
            Self::Auto => detect_shell_from_env(),
        }
    }
}

pub fn detect_shell_from_env() -> ResolvedShell {
    let shell = std::env::var("SHELL").unwrap_or_default();
    let name = Path::new(&shell)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    match name {
        "zsh" => ResolvedShell::Zsh,
        "fish" => ResolvedShell::Fish,
        _ => ResolvedShell::Bash,
    }
}

pub fn shell_config_path(shell: ResolvedShell) -> Result<PathBuf> {
    match shell {
        ResolvedShell::Bash => {
            let home = dirs::home_dir().context("could not resolve HOME directory")?;
            Ok(home.join(".bashrc"))
        }
        ResolvedShell::Zsh => {
            if let Ok(zdotdir) = std::env::var("ZDOTDIR")
                && !zdotdir.is_empty()
            {
                return Ok(PathBuf::from(zdotdir).join(".zshrc"));
            }
            let home = dirs::home_dir().context("could not resolve HOME directory")?;
            Ok(home.join(".zshrc"))
        }
        ResolvedShell::Fish => {
            let cfg = dirs::config_dir().context("could not resolve XDG_CONFIG_HOME / ~/.config")?;
            Ok(cfg.join("fish/conf.d/clipguard.fish"))
        }
    }
}

pub fn render_shell_block(shell: ResolvedShell) -> String {
    match shell {
        ResolvedShell::Bash => format!(
            "{BLOCK_BEGIN}\n\
             # Managed by clipguard (`clipguard install --shell` to update)\n\
             # Auto-unwraps multi-line middle-click / Ctrl+Shift+V bracketed pastes (preserves heredocs)\n\
             # Alt+V: smart-unwrap clipboard into prompt | Alt+Shift+V: tight-unwrap (URLs/tokens)\n\
             if [[ $- == *i* ]]; then\n\
               _clipguard_bracketed_paste() {{\n\
                 local buf=\"\" chunk=\"\"\n\
                 while IFS= read -r -s -d '~' -t 0.5 chunk; do\n\
                   buf+=\"${{chunk}}~\"\n\
                   if [[ \"$buf\" == *$'\\e[201~' ]]; then\n\
                     buf=\"${{buf%$'\\e[201~'}}\"\n\
                     chunk=\"\"\n\
                     break\n\
                   fi\n\
                   chunk=\"\"\n\
                 done\n\
                 buf+=\"$chunk\"\n\
                 local out=\"$buf\"\n\
                 if [[ \"$buf\" == *$'\\n'* || \"$buf\" == *$'\\r'* || \"$buf\" == *$'\\f'* ]]; then\n\
                   out=\"$(printf '%s' \"$buf\" | clipguard unwrap --stdin --stdout --preserve-scripts 2>/dev/null)\" || out=\"$buf\"\n\
                 fi\n\
                 READLINE_LINE=\"${{READLINE_LINE:0:$READLINE_POINT}}${{out}}${{READLINE_LINE:$READLINE_POINT}}\"\n\
                 READLINE_POINT=$((READLINE_POINT + ${{#out}}))\n\
               }}\n\
               _clipguard_paste_unwrap() {{\n\
                 local unwrapped\n\
                 unwrapped=\"$(clipguard unwrap --stdout 2>/dev/null)\" || return\n\
                 READLINE_LINE=\"${{READLINE_LINE:0:$READLINE_POINT}}${{unwrapped}}${{READLINE_LINE:$READLINE_POINT}}\"\n\
                 READLINE_POINT=$((READLINE_POINT + ${{#unwrapped}}))\n\
               }}\n\
               _clipguard_paste_unwrap_tight() {{\n\
                 local unwrapped\n\
                 unwrapped=\"$(clipguard unwrap --tight --stdout 2>/dev/null)\" || return\n\
                 READLINE_LINE=\"${{READLINE_LINE:0:$READLINE_POINT}}${{unwrapped}}${{READLINE_LINE:$READLINE_POINT}}\"\n\
                 READLINE_POINT=$((READLINE_POINT + ${{#unwrapped}}))\n\
               }}\n\
               bind 'set enable-bracketed-paste on'\n\
               bind -x '\"\\e[200~\": _clipguard_bracketed_paste'\n\
               bind -x '\"\\ev\": _clipguard_paste_unwrap'\n\
               bind -x '\"\\eV\": _clipguard_paste_unwrap_tight'\n\
             fi\n\
             {BLOCK_END}\n"
        ),
        ResolvedShell::Zsh => format!(
            "{BLOCK_BEGIN}\n\
             # Managed by clipguard (`clipguard install --shell` to update)\n\
             # Auto-unwraps multi-line middle-click / Ctrl+Shift+V bracketed pastes (preserves heredocs)\n\
             # Alt+V: smart-unwrap clipboard into prompt | Alt+Shift+V: tight-unwrap (URLs/tokens)\n\
             if [[ -o interactive ]]; then\n\
               _clipguard_bracketed_paste() {{\n\
                 local pasted=\"\"\n\
                 zle .bracketed-paste pasted\n\
                 if [[ \"$pasted\" == *$'\\n'* || \"$pasted\" == *$'\\r'* || \"$pasted\" == *$'\\f'* ]]; then\n\
                   local unwrapped\n\
                   unwrapped=\"$(printf '%s' \"$pasted\" | clipguard unwrap --stdin --stdout --preserve-scripts 2>/dev/null)\" && pasted=\"$unwrapped\"\n\
                 fi\n\
                 LBUFFER+=\"$pasted\"\n\
               }}\n\
               _clipguard_paste_unwrap() {{\n\
                 local unwrapped\n\
                 unwrapped=\"$(clipguard unwrap --stdout 2>/dev/null)\" || return\n\
                 LBUFFER+=\"$unwrapped\"\n\
               }}\n\
               _clipguard_paste_unwrap_tight() {{\n\
                 local unwrapped\n\
                 unwrapped=\"$(clipguard unwrap --tight --stdout 2>/dev/null)\" || return\n\
                 LBUFFER+=\"$unwrapped\"\n\
               }}\n\
               zle -N bracketed-paste _clipguard_bracketed_paste\n\
               zle -N _clipguard_paste_unwrap\n\
               zle -N _clipguard_paste_unwrap_tight\n\
               bindkey '\\ev' _clipguard_paste_unwrap\n\
               bindkey '\\eV' _clipguard_paste_unwrap_tight\n\
             fi\n\
             {BLOCK_END}\n"
        ),
        ResolvedShell::Fish => format!(
            "{BLOCK_BEGIN}\n\
             # Managed by clipguard (`clipguard install --shell` to update)\n\
             # Alt+V: smart-unwrap clipboard into prompt | Alt+Shift+V: tight-unwrap (URLs/tokens)\n\
             if status is-interactive\n\
                 function _clipguard_paste_unwrap\n\
                     set -l unwrapped (clipguard unwrap --stdout 2>/dev/null | string collect)\n\
                     if test -n \"$unwrapped\"\n\
                         commandline -i -- $unwrapped\n\
                     end\n\
                 end\n\
                 function _clipguard_paste_unwrap_tight\n\
                     set -l unwrapped (clipguard unwrap --tight --stdout 2>/dev/null | string collect)\n\
                     if test -n \"$unwrapped\"\n\
                         commandline -i -- $unwrapped\n\
                     end\n\
                 end\n\
                 bind \\ev _clipguard_paste_unwrap\n\
                 bind \\eV _clipguard_paste_unwrap_tight\n\
             end\n\
             {BLOCK_END}\n"
        ),
    }
}

pub fn install_shell_keybind(target: ShellTarget) -> Result<()> {
    let shell = target.resolve();
    let path = shell_config_path(shell)?;
    let changed = apply_shell_config(&path, shell)?;
    if changed {
        println!(
            "Installed ClipGuard unwrap keybinds (Alt+V / Alt+Shift+V) for {shell} in {}",
            path.display()
        );
        match shell {
            ResolvedShell::Bash => println!("Reload with: source {}", path.display()),
            ResolvedShell::Zsh => println!("Reload with: source {}", path.display()),
            ResolvedShell::Fish => println!("Open a new fish shell (or run `source {}`).", path.display()),
        }
    } else {
        println!(
            "Shell unwrap keybinds for {shell} already up to date: {}",
            path.display()
        );
    }
    Ok(())
}

pub fn apply_shell_config(path: &Path, shell: ResolvedShell) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let block = render_shell_block(shell);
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
    println!("Backed up existing {shell} config to {}", backup.display());

    fs::write(path, updated).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(true)
}

#[derive(Debug, Clone, Copy)]
pub struct TerminatorOptions {
    pub copy_on_selection: bool,
    pub putty_paste_style: bool,
    pub putty_paste_style_source_clipboard: bool,
    pub disable_mouse_paste: bool,
}

impl From<GhosttyOptions> for TerminatorOptions {
    fn from(opts: GhosttyOptions) -> Self {
        Self {
            copy_on_selection: matches!(
                opts.copy_on_select,
                CopyOnSelect::Both | CopyOnSelect::Clipboard
            ),
            putty_paste_style: matches!(
                opts.right_click,
                RightClickAction::Paste | RightClickAction::CopyOrPaste
            ),
            putty_paste_style_source_clipboard: matches!(
                opts.middle_click,
                MiddleClickAction::ClipboardPaste
            ),
            disable_mouse_paste: matches!(opts.middle_click, MiddleClickAction::Ignore),
        }
    }
}

pub fn install_terminator_config(opts: TerminatorOptions) -> Result<()> {
    let path = terminator_config_path()?;
    let changed = apply_terminator_config(&path, opts)?;
    if changed {
        println!(
            "Applied ClipGuard settings to {} (copy_on_selection={}, putty_paste_style={}, putty_paste_style_source_clipboard={}, disable_mouse_paste={})",
            path.display(),
            opts.copy_on_selection,
            opts.putty_paste_style,
            opts.putty_paste_style_source_clipboard,
            opts.disable_mouse_paste,
        );
        println!("Restart Terminator for changes to take effect.");
    } else {
        println!("Terminator config already up to date: {}", path.display());
    }
    Ok(())
}

fn py_bool(v: bool) -> &'static str {
    if v { "True" } else { "False" }
}

/// Set or insert `key = value` inside a ConfigObj section (e.g. `[global_config]` or `[[default]]`).
fn upsert_configobj_key(
    lines: &mut Vec<String>,
    section_header: &str,
    indent: &str,
    key: &str,
    value: &str,
) {
    let section_idx = lines.iter().position(|l| l.trim() == section_header);
    let Some(start) = section_idx else {
        if !lines.is_empty() && !lines.last().is_some_and(|l| l.is_empty()) {
            lines.push(String::new());
        }
        lines.push(section_header.to_string());
        lines.push(format!("{indent}{key} = {value}"));
        return;
    };

    let section_depth = section_header
        .chars()
        .take_while(|&c| c == '[')
        .count();

    let mut end = lines.len();
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let depth = trimmed.chars().take_while(|&c| c == '[').count();
            if depth <= section_depth || depth > section_depth {
                end = i;
                break;
            }
        }
    }

    for line in &mut lines[start + 1..end] {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if let Some((k, _)) = trimmed.split_once('=')
            && k.trim() == key
        {
            *line = format!("{indent}{key} = {value}");
            return;
        }
    }

    lines.insert(end, format!("{indent}{key} = {value}"));
}

pub fn apply_terminator_config(path: &Path, opts: TerminatorOptions) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let existing = if path.exists() {
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?
    } else {
        "[global_config]\n[keybindings]\n[profiles]\n  [[default]]\n[layouts]\n  [[default]]\n    [[[window0]]]\n      type = Window\n      parent = \"\"\n    [[[child1]]]\n      type = Terminal\n      parent = window0\n[plugins]\n".to_string()
    };

    let mut lines: Vec<String> = existing.lines().map(ToString::to_string).collect();

    // Ensure [profiles] and [[default]] exist
    if !lines.iter().any(|l| l.trim() == "[profiles]") {
        lines.push("[profiles]".to_string());
        lines.push("  [[default]]".to_string());
    } else if !lines.iter().any(|l| l.trim() == "[[default]]")
        && let Some(p_idx) = lines.iter().position(|l| l.trim() == "[profiles]")
    {
        lines.insert(p_idx + 1, "  [[default]]".to_string());
    }

    upsert_configobj_key(
        &mut lines,
        "[global_config]",
        "  ",
        "putty_paste_style",
        py_bool(opts.putty_paste_style),
    );
    upsert_configobj_key(
        &mut lines,
        "[global_config]",
        "  ",
        "putty_paste_style_source_clipboard",
        py_bool(opts.putty_paste_style_source_clipboard),
    );
    upsert_configobj_key(
        &mut lines,
        "[global_config]",
        "  ",
        "disable_mouse_paste",
        py_bool(opts.disable_mouse_paste),
    );
    upsert_configobj_key(&mut lines, "[global_config]", "  ", "smart_copy", "True");
    upsert_configobj_key(
        &mut lines,
        "[[default]]",
        "    ",
        "copy_on_selection",
        py_bool(opts.copy_on_selection),
    );

    let mut updated = lines.join("\n");
    updated.push('\n');

    if path.exists() && updated == existing {
        return Ok(false);
    }

    if path.exists() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let backup = path.with_extension(format!("bak.{ts}"));
        fs::copy(path, &backup)
            .with_context(|| format!("failed to back up to {}", backup.display()))?;
        println!("Backed up existing Terminator config to {}", backup.display());
    }

    fs::write(path, updated).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(true)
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
    } else if let Some(legacy_pos) = existing.find(LEGACY_MARKER) {
        // Migrate legacy v0.1 ClipGuard block to the managed BEGIN/END block.
        let line_start = existing[..legacy_pos]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let mut out = String::with_capacity(line_start + block.len());
        out.push_str(&existing[..line_start]);
        out.push_str(&block);
        out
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

        // Migrates legacy v0.1 block in-place while preserving user settings above it
        fs::write(
            &cfg,
            "font-size = 13\n\n# === ClipGuard: Unified Clipboard Config for Ghostty 1.4+ ===\ncopy-on-select = both\n",
        )
        .unwrap();
        assert!(apply_ghostty_config(&cfg, defaults).unwrap());
        let migrated = fs::read_to_string(&cfg).unwrap();
        assert!(migrated.contains("font-size = 13"));
        assert!(migrated.contains(BLOCK_BEGIN));
        assert!(migrated.contains("middle-click-action = clipboard-paste"));
        assert!(!migrated.contains(LEGACY_MARKER));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn terminator_config_install_and_reconfigure() {
        let dir = std::env::temp_dir().join(format!(
            "clipguard-test-terminator-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cfg = dir.join("config");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &cfg,
            "[global_config]\n  putty_paste_style = True\n[profiles]\n  [[default]]\n    font = Monospace 11\n",
        )
        .unwrap();

        let defaults = TerminatorOptions::from(GhosttyOptions::default());
        assert!(apply_terminator_config(&cfg, defaults).unwrap());
        assert!(!apply_terminator_config(&cfg, defaults).unwrap());

        let content = fs::read_to_string(&cfg).unwrap();
        assert!(content.contains("font = Monospace 11"));
        assert!(content.contains("putty_paste_style = False"));
        assert!(content.contains("putty_paste_style_source_clipboard = True"));
        assert!(content.contains("disable_mouse_paste = False"));
        assert!(content.contains("copy_on_selection = True"));

        let custom = TerminatorOptions::from(GhosttyOptions {
            copy_on_select: CopyOnSelect::None,
            right_click: RightClickAction::ContextMenu,
            middle_click: MiddleClickAction::Ignore,
        });
        assert!(apply_terminator_config(&cfg, custom).unwrap());
        let updated = fs::read_to_string(&cfg).unwrap();
        assert!(updated.contains("putty_paste_style_source_clipboard = False"));
        assert!(updated.contains("disable_mouse_paste = True"));
        assert!(updated.contains("copy_on_selection = False"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mirror_config_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "clipguard-test-mirror-cfg-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cfg = dir.join("config.json");
        assert!(!read_mirror_config_at(&cfg));
        write_mirror_config_at(&cfg, true).unwrap();
        assert!(read_mirror_config_at(&cfg));
        write_mirror_config_at(&cfg, false).unwrap();
        assert!(!read_mirror_config_at(&cfg));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_config_install_is_idempotent_across_shells() {
        for (shell, expected_marker) in [
            (ResolvedShell::Bash, "bind -x '\"\\ev\": _clipguard_paste_unwrap'"),
            (ResolvedShell::Zsh, "bindkey '\\ev' _clipguard_paste_unwrap"),
            (ResolvedShell::Fish, "bind \\ev _clipguard_paste_unwrap"),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "clipguard-test-shell-{shell}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            let cfg = dir.join("rc");
            fs::create_dir_all(&dir).unwrap();
            fs::write(&cfg, "# existing rc\n").unwrap();

            assert!(apply_shell_config(&cfg, shell).unwrap());
            assert!(!apply_shell_config(&cfg, shell).unwrap());

            let content = fs::read_to_string(&cfg).unwrap();
            assert!(content.contains("# existing rc"));
            assert!(content.contains(expected_marker));
            assert_eq!(content.matches(BLOCK_BEGIN).count(), 1);
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

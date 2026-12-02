use crate::install::{
    EXTENSION_UUID, detect_shell_from_env, extension_dir, ghostty_config_path, shell_config_path,
    terminator_config_path,
};
use std::env;
use std::fs;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Warn,
    Missing,
}

#[derive(Debug, Clone)]
pub struct CheckResult {
    pub label: String,
    pub status: CheckStatus,
    pub detail: String,
}

fn command_exists(bin: &str) -> bool {
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
}

pub fn audit_ghostty_config(content: &str) -> Vec<CheckResult> {
    let rules: [(&str, &str, &[&str]); 6] = [
        (
            "Ghostty copy-on-select",
            "copy-on-select",
            &["both", "clipboard", "primary", "none"],
        ),
        ("Ghostty mouse-shift-capture", "mouse-shift-capture", &["never"]),
        (
            "Ghostty right-click-action",
            "right-click-action",
            &["context-menu", "ignore", "copy", "paste", "copy-or-paste"],
        ),
        (
            "Ghostty middle-click-action",
            "middle-click-action",
            &["clipboard-paste", "primary-paste", "ignore"],
        ),
        ("Ghostty Shift+Insert paste", "shift+insert=paste_from_clipboard", &[]),
        ("Ghostty OSC 52 read guard", "clipboard-read", &["ask", "deny"]),
    ];

    let mut out = Vec::new();
    for (label, key, allowed) in rules {
        let mut found_val: Option<String> = None;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.is_empty() {
                continue;
            }
            if allowed.is_empty() {
                if trimmed.contains(key) {
                    found_val = Some(key.to_string());
                }
            } else if let Some((k, v)) = trimmed.split_once('=')
                && k.trim() == key
                && allowed.contains(&v.trim())
            {
                found_val = Some(v.trim().to_string());
            }
        }

        out.push(CheckResult {
            label: label.to_string(),
            status: if found_val.is_some() {
                CheckStatus::Ok
            } else {
                CheckStatus::Warn
            },
            detail: match found_val {
                Some(v) if allowed.is_empty() => format!("{v} configured"),
                Some(v) => format!("{key} = {v}"),
                None => "not set — run `clipguard install --ghostty`".to_string(),
            },
        });
    }
    out
}

pub fn audit_terminator_config(content: &str) -> Vec<CheckResult> {
    let rules: [(&str, &str, &[&str]); 3] = [
        ("Terminator putty_paste_style", "putty_paste_style", &["False"]),
        (
            "Terminator disable_mouse_paste",
            "disable_mouse_paste",
            &["True", "False"],
        ),
        (
            "Terminator copy_on_selection",
            "copy_on_selection",
            &["True", "False"],
        ),
    ];

    let mut out = Vec::new();
    for (label, key, allowed) in rules {
        let mut found_val: Option<String> = None;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.is_empty() {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=')
                && k.trim() == key
                && allowed.contains(&v.trim())
            {
                found_val = Some(v.trim().to_string());
            }
        }

        out.push(CheckResult {
            label: label.to_string(),
            status: if found_val.is_some() {
                CheckStatus::Ok
            } else {
                CheckStatus::Warn
            },
            detail: match found_val {
                Some(v) => format!("{key} = {v}"),
                None => "not set — run `clipguard install --terminator`".to_string(),
            },
        });
    }
    out
}

pub fn run_doctor() -> Vec<CheckResult> {
    let mut results = Vec::new();

    let session = env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into());
    let desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".into());
    results.push(CheckResult {
        label: "Desktop session".into(),
        status: if session == "wayland" && desktop.to_uppercase().contains("GNOME") {
            CheckStatus::Ok
        } else {
            CheckStatus::Warn
        },
        detail: format!("{desktop} ({session})"),
    });

    results.push(CheckResult {
        label: "wl-clipboard".into(),
        status: if command_exists("wl-copy") && command_exists("wl-paste") {
            CheckStatus::Ok
        } else {
            CheckStatus::Missing
        },
        detail: if command_exists("wl-copy") && command_exists("wl-paste") {
            "wl-copy & wl-paste installed".into()
        } else {
            "install wl-clipboard for CLI/TUI tools".into()
        },
    });

    match extension_dir() {
        Ok(dir) if dir.join("extension.js").exists() => {
            let enabled = Command::new("gnome-extensions")
                .args(["list", "--enabled"])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).contains(EXTENSION_UUID))
                .unwrap_or(false);
            results.push(CheckResult {
                label: "ClipGuard GNOME extension".into(),
                status: if enabled {
                    CheckStatus::Ok
                } else {
                    CheckStatus::Warn
                },
                detail: if enabled {
                    format!("installed & enabled ({EXTENSION_UUID})")
                } else {
                    format!(
                        "installed at {}, not yet enabled (log out/in then `gnome-extensions enable {EXTENSION_UUID}`)",
                        dir.display()
                    )
                },
            });
        }
        _ => results.push(CheckResult {
            label: "ClipGuard GNOME extension".into(),
            status: CheckStatus::Missing,
            detail: "not installed — run `clipguard install --extension`".into(),
        }),
    }

    match ghostty_config_path() {
        Ok(path) if path.exists() => match fs::read_to_string(&path) {
            Ok(content) => results.extend(audit_ghostty_config(&content)),
            Err(e) => results.push(CheckResult {
                label: "Ghostty config".into(),
                status: CheckStatus::Warn,
                detail: format!("could not read {}: {e}", path.display()),
            }),
        },
        Ok(path) => results.push(CheckResult {
            label: "Ghostty config".into(),
            status: CheckStatus::Missing,
            detail: format!("{} not found — run `clipguard install --ghostty`", path.display()),
        }),
        Err(e) => results.push(CheckResult {
            label: "Ghostty config".into(),
            status: CheckStatus::Warn,
            detail: e.to_string(),
        }),
    }

    if command_exists("terminator") {
        match terminator_config_path() {
            Ok(path) if path.exists() => match fs::read_to_string(&path) {
                Ok(content) => results.extend(audit_terminator_config(&content)),
                Err(e) => results.push(CheckResult {
                    label: "Terminator config".into(),
                    status: CheckStatus::Warn,
                    detail: format!("could not read {}: {e}", path.display()),
                }),
            },
            Ok(path) => results.push(CheckResult {
                label: "Terminator config".into(),
                status: CheckStatus::Missing,
                detail: format!(
                    "{} not found — run `clipguard install --terminator`",
                    path.display()
                ),
            }),
            Err(e) => results.push(CheckResult {
                label: "Terminator config".into(),
                status: CheckStatus::Warn,
                detail: e.to_string(),
            }),
        }
    }

    let shell = detect_shell_from_env();
    match shell_config_path(shell) {
        Ok(path) if path.exists() => match fs::read_to_string(&path) {
            Ok(content) if content.contains("_clipguard_paste_unwrap") => results.push(CheckResult {
                label: format!("Shell unwrap ({shell})"),
                status: CheckStatus::Ok,
                detail: format!(
                    "auto-unwrap middle-click/paste + Alt+V configured in {}",
                    path.display()
                ),
            }),
            Ok(_) => results.push(CheckResult {
                label: format!("Shell unwrap ({shell})"),
                status: CheckStatus::Warn,
                detail: "not set — run `clipguard install --shell` for Alt+V unwrapped paste".into(),
            }),
            Err(e) => results.push(CheckResult {
                label: format!("Shell unwrap ({shell})"),
                status: CheckStatus::Warn,
                detail: format!("could not read {}: {e}", path.display()),
            }),
        },
        Ok(_) => results.push(CheckResult {
            label: format!("Shell unwrap ({shell})"),
            status: CheckStatus::Warn,
            detail: "not set — run `clipguard install --shell` for Alt+V unwrapped paste".into(),
        }),
        Err(e) => results.push(CheckResult {
            label: format!("Shell unwrap ({shell})"),
            status: CheckStatus::Warn,
            detail: e.to_string(),
        }),
    }

    results
}

pub fn print_doctor() {
    for r in run_doctor() {
        let icon = match r.status {
            CheckStatus::Ok => "✓",
            CheckStatus::Warn => "!",
            CheckStatus::Missing => "✗",
        };
        println!("[{icon}] {:<28} {}", r.label, r.detail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghostty_audit_detects_unified_settings() {
        let cfg = "\
            copy-on-select = both\n\
            mouse-shift-capture = never\n\
            right-click-action = context-menu\n\
            middle-click-action = clipboard-paste\n\
            keybind = shift+insert=paste_from_clipboard\n\
            clipboard-read = ask\n\
        ";
        let res = audit_ghostty_config(cfg);
        assert!(res.iter().all(|r| r.status == CheckStatus::Ok));
    }

    #[test]
    fn ghostty_audit_ignores_commented_lines() {
        let cfg = "# copy-on-select = both\n";
        let res = audit_ghostty_config(cfg);
        assert!(res.iter().all(|r| r.status == CheckStatus::Warn));
    }
}

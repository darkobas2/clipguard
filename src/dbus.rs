use anyhow::{Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use zbus::{Connection, proxy};

pub const DBUS_DEST: &str = "org.gnome.Shell";
pub const DBUS_PATH: &str = "/io/github/darkobas2/ClipGuard";

#[proxy(
    interface = "io.github.darkobas2.ClipGuard",
    default_service = "org.gnome.Shell",
    default_path = "/io/github/darkobas2/ClipGuard"
)]
trait ClipGuard {
    fn get_status(&self) -> zbus::Result<String>;
    fn clear(&self, target: &str) -> zbus::Result<bool>;
    fn set_mirror(&self, enabled: bool) -> zbus::Result<bool>;

    #[zbus(signal)]
    fn changed(&self, json: &str) -> zbus::Result<()>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BufferState {
    pub empty: bool,
    pub secret: bool,
    #[serde(default)]
    pub mirrored: bool,
    pub kind: String,
    pub mime_count: usize,
    pub source_app: Option<String>,
    pub age_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    #[serde(default)]
    pub mirror_enabled: bool,
    pub most_recent: Option<String>,
    pub clipboard: BufferState,
    pub primary: BufferState,
}

impl BufferState {
    pub fn format_summary(&self, is_recent: bool) -> String {
        if self.empty {
            return "Empty".to_string();
        }
        let mut parts = Vec::new();
        if is_recent {
            parts.push("★ Latest".to_string());
        }
        if self.secret {
            parts.push("🔒 Secret (protected)".to_string());
        } else {
            parts.push(self.kind.clone());
        }
        if self.mirrored {
            if let Some(app) = &self.source_app {
                parts.push(format!("mirrored from {app}"));
            } else {
                parts.push("mirrored".to_string());
            }
        } else if let Some(app) = &self.source_app {
            parts.push(format!("from {app}"));
        }
        if let Some(secs) = self.age_secs {
            parts.push(format_age(secs));
        }
        parts.join("  •  ")
    }
}

pub fn format_age(secs: u64) -> String {
    if secs < 5 {
        "just now".to_string()
    } else if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

impl ClipboardSnapshot {
    pub fn render_human(&self) -> String {
        let clip_recent = self.most_recent.as_deref() == Some("clipboard");
        let prim_recent = self.most_recent.as_deref() == Some("primary");
        let mirror_line = if self.mirror_enabled {
            "Enabled  (one-way C → P; PRIMARY never overwrites C; 🔒 secrets, files & images skipped)"
        } else {
            "Disabled (strict zero-read)"
        };
        format!(
            "CLIPBOARD (Ctrl+V / Ctrl+Shift+V):      {}\nPRIMARY   (Middle-click / Shift+Ins):   {}\nMIRROR    (Text C → P):                 {}",
            self.clipboard.format_summary(clip_recent),
            self.primary.format_summary(prim_recent),
            mirror_line,
        )
    }
}

async fn connect_proxy() -> Result<ClipGuardProxy<'static>> {
    let conn = Connection::session()
        .await
        .context("failed to connect to session D-Bus")?;
    ClipGuardProxy::new(&conn)
        .await
        .context("failed to create ClipGuard D-Bus proxy")
}

pub async fn fetch_status() -> Result<ClipboardSnapshot> {
    let proxy = connect_proxy().await?;
    let raw = proxy.get_status().await.with_context(|| {
        format!(
            "ClipGuard GNOME Shell extension not reachable at {DBUS_DEST} {DBUS_PATH}.\n\
             Run `clipguard install --extension` and ensure the extension is enabled."
        )
    })?;
    serde_json::from_str(&raw).context("invalid JSON returned by ClipGuard extension")
}

pub async fn clear_buffer(target: &str) -> Result<bool> {
    let proxy = connect_proxy().await?;
    proxy
        .clear(target)
        .await
        .context("failed to call ClipGuard.Clear over D-Bus")
}

pub async fn set_mirror(enabled: bool) -> Result<bool> {
    let proxy = connect_proxy().await?;
    proxy
        .set_mirror(enabled)
        .await
        .context("failed to call ClipGuard.SetMirror over D-Bus")
}

pub async fn watch_changes(json_output: bool) -> Result<()> {
    let proxy = connect_proxy().await?;

    // Print initial state immediately
    if let Ok(raw) = proxy.get_status().await {
        print_event(&raw, json_output)?;
    }

    let mut stream = proxy
        .receive_changed()
        .await
        .context("failed to subscribe to ClipGuard.Changed D-Bus signal")?;

    while let Some(signal) = stream.next().await {
        let args = signal.args().context("failed to decode Changed signal")?;
        print_event(args.json, json_output)?;
    }
    Ok(())
}

fn print_event(raw: &str, json_output: bool) -> Result<()> {
    if json_output {
        println!("{raw}");
    } else {
        let snap: ClipboardSnapshot =
            serde_json::from_str(raw).context("invalid JSON in ClipGuard event")?;
        println!("---\n{}", snap.render_human());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_snapshot_and_formats_human() {
        let raw = r#"{
            "most_recent": "clipboard",
            "clipboard": {
                "empty": false,
                "secret": false,
                "kind": "Plain Text",
                "mime_count": 3,
                "source_app": "Ghostty",
                "age_secs": 12
            },
            "primary": {
                "empty": true,
                "secret": false,
                "kind": "Empty",
                "mime_count": 0,
                "source_app": null,
                "age_secs": null
            }
        }"#;
        let snap: ClipboardSnapshot = serde_json::from_str(raw).unwrap();
        let out = snap.render_human();
        assert!(out.contains("★ Latest"));
        assert!(out.contains("Plain Text"));
        assert!(out.contains("from Ghostty"));
        assert!(out.contains("12s ago"));
        assert!(out.contains("Empty"));
    }

    #[test]
    fn formats_secret_without_leaking_payload() {
        let buf = BufferState {
            empty: false,
            secret: true,
            mirrored: false,
            kind: "Secret (protected)".to_string(),
            mime_count: 2,
            source_app: Some("KeePassXC".to_string()),
            age_secs: Some(3),
        };
        let rendered = buf.format_summary(true);
        assert!(rendered.contains("🔒 Secret (protected)"));
        assert!(rendered.contains("just now"));
    }

    #[test]
    fn formats_mirrored_buffer_and_mirror_status() {
        let raw = r#"{
            "mirror_enabled": true,
            "most_recent": "clipboard",
            "clipboard": {
                "empty": false,
                "secret": false,
                "mirrored": false,
                "kind": "Plain Text",
                "mime_count": 2,
                "source_app": "Ghostty",
                "age_secs": 1
            },
            "primary": {
                "empty": false,
                "secret": false,
                "mirrored": true,
                "kind": "Plain Text",
                "mime_count": 2,
                "source_app": "Ghostty",
                "age_secs": 1
            }
        }"#;
        let snap: ClipboardSnapshot = serde_json::from_str(raw).unwrap();
        let out = snap.render_human();
        assert!(out.contains("mirrored from Ghostty"));
        assert!(out.contains("MIRROR    (Text C → P):                 Enabled"));
    }
}

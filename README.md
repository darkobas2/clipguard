# ClipGuard

Zero-read Linux clipboard status indicator, Ghostty 1.4 / TUI harness unifier, and GNOME Shell 51 D-Bus bridge — written in **Rust (edition 2024)** with an embedded thin GNOME Shell extension.

## Architecture

- **Rust CLI (`clipguard`)** (`clap` + `zbus` + `tokio`):
  - Embeds the GNOME Shell extension and Ghostty config via `include_str!`.
  - Queries or streams live clipboard metadata over session D-Bus (`io.github.darkobas2.ClipGuard`).
  - Audits Ghostty, `wl-clipboard`, and GNOME extension state (`clipguard doctor`).
- **Thin GNOME Shell 51 bridge (`extension/clipguard@markoman/`)**:
  - Required on GNOME Wayland because Mutter 51 does not expose `ext_data_control_manager_v1` to standalone processes.
  - Listens strictly to `Meta.Selection::owner-changed`, renders top-bar `C` / `P` pills, and exports metadata over D-Bus.

## Security Guarantee (Zero-Read)

ClipGuard **never reads, transfers, logs, or persists clipboard contents**:
- Inspects only offered MIME type names (`get_mimetypes()`).
- Detects password-manager secret hints (`x-kde-passwordManagerHint`, `application/x-password`, etc.) and flags them with `🔒`.
- Never calls `read_async()`, `transfer_async()`, `get_text()`, or `get_content()`.

## Top-Bar Indicator

- **Blue `●C` / `●P`** — active and **most recently updated**
- **Grey `C` / `P`** — active (older)
- **Dim `C` / `P`** — empty
- **Yellow `C🔒` / `P🔒`** — marked sensitive/secret by a password manager

## Build & Install

```bash
cargo install --path .

# Install the embedded GNOME Shell extension AND apply Ghostty + Terminator unified clipboard configs:
clipguard install --all

# Or target a single terminal and customize mouse/selection behavior (updates in-place with backup):
clipguard install --ghostty --terminator \
  --right-click context-menu \
  --middle-click clipboard-paste \
  --copy-on-select both

# Verify your setup:
clipguard doctor
```

> **Note (GNOME Wayland):** The first time you install a new GNOME Shell extension, log out and log back in once so GNOME Shell discovers it, then run `gnome-extensions enable clipguard@markoman`.

## Usage

```bash
clipguard status            # Show CLIPBOARD & PRIMARY metadata
clipguard status --json     # JSON metadata output
clipguard watch             # Stream live changes over D-Bus
clipguard clear --both      # Clear CLIPBOARD and PRIMARY
clipguard doctor            # Audit Ghostty, wl-clipboard, and extension
clipguard uninstall         # Disable and remove the GNOME Shell extension
```

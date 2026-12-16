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

## Security Guarantee (Zero-Read by Default + Secret-Safe Optional Mirror)

By default, ClipGuard's indicator and D-Bus bridge **never read, transfer, log, or persist clipboard contents**:
- Inspects only offered MIME type names (`get_mimetypes()`).
- Detects password-manager secret hints (`x-kde-passwordManagerHint`, `application/x-password`, etc.) and flags them with `🔒`.
- Never calls `read_async()`, `transfer_async()`, `get_text()`, or `get_content()` while mirror mode is off.
- **Optional `C → P` Text Mirror (`clipguard mirror on` or top-bar menu switch):** Syncs plain/rich text one-way from `CLIPBOARD` to `PRIMARY` (so `Ctrl+C` and TUI OSC 52 / `wl-copy` copies from OpenCode, Claude Code, `agy`, etc. also populate `PRIMARY` for middle-click / `Shift+Insert` in Terminator and GTK apps, without browser/editor `PRIMARY` selections ever clobbering `CLIPBOARD` or stealing `PRIMARY` when it already matches), while **still checking MIME types first and refusing to read or mirror `🔒` secrets, copied files/URIs, images, or binary data**.
- The explicit, user-triggered `clipguard unwrap` command checks `wl-paste --list-types` first and **refuses** to read if any secret/password-manager MIME hint is present.

## Top-Bar Indicator

- **Blue `●C` / `●P`** — active and **most recently updated**
- **`→` between `C` and `P`** — optional one-way `C → P` text mirroring is enabled
- **Grey `C` / `P`** — active (older or mirrored)
- **Dim `C` / `P`** — empty
- **Yellow `C🔒` / `P🔒`** — marked sensitive/secret by a password manager

## Build & Install

```bash
cargo install --path .

# Install the embedded GNOME Shell extension AND apply Ghostty + Terminator unified clipboard configs:
clipguard install --all

# Or also enable optional one-way C → P plain-text mirroring during install:
clipguard install --all --mirror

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
clipguard status            # Show CLIPBOARD, PRIMARY & MIRROR metadata
clipguard status --json     # JSON metadata output
clipguard watch             # Stream live changes over D-Bus
clipguard mirror on         # Enable optional one-way C → P text mirroring (skips 🔒 secrets/files/images)
clipguard mirror off        # Return to strict zero-read mode
clipguard mirror toggle     # Toggle C → P text mirroring
clipguard clear --both      # Clear CLIPBOARD and PRIMARY
clipguard unwrap            # Unwrap multi-line TUI clipboard command in-place
clipguard unwrap --tight    # Join wrapped URL/token/hash with no spaces
clipguard unwrap --stdout   # Print unwrapped text without modifying clipboard
clipguard install --shell   # Bind Alt+V (smart) & Alt+Shift+V (tight) in bash/zsh/fish
clipguard doctor            # Audit Ghostty, Terminator, wl-clipboard, shell, and extension
clipguard uninstall         # Disable and remove the GNOME Shell extension
```

## Fixing Multi-Line TUI Harness Copy/Paste

TUI harnesses (Claude Code, OpenCode, `agy`, etc.) render output inside fixed-width layout boxes with hard newlines, gutters (`│`, `▎`), and page/frame dividers. After running `clipguard install --shell`:

- **Middle-click, `Ctrl+Shift+V`, or `Shift+Insert`** (Bash & Zsh): Automatically unwraps multi-line bracketed pastes into a clean single-line command without executing it (while preserving intentional heredocs like `cat <<EOF` and `#!` scripts, and never reading the clipboard in the background).
- **Inside mouse-capturing TUIs (`Shift + drag` & `Shift + middle-click`)**: When a TUI harness (Claude Code, OpenCode, `agy`, `tmux`, `nvim`) enables mouse reporting, plain clicks are forwarded to the TUI — hold **`Shift` + drag** to select and **`Shift` + middle-click** (or `Ctrl+Shift+V`) to paste in both Ghostty and Terminator.
- **`Alt+V`**: Explicitly smart-unwraps `CLIPBOARD` into your prompt.
- **`Alt+Shift+V`**: Tight-joins wrapped URLs, hashes, or long tokens with no spaces.
- **`clipguard unwrap`**: Cleans `CLIPBOARD` and `PRIMARY` in-place before pasting into any app.

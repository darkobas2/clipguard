mod dbus;
mod doctor;
mod install;
mod unwrap;

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use install::{
    CopyOnSelect, GhosttyOptions, MiddleClickAction, RightClickAction, ShellTarget,
    TerminatorOptions,
};
use unwrap::{UnwrapMode, UnwrapOptions};

#[derive(Parser)]
#[command(
    name = "clipguard",
    version,
    about = "Zero-read Linux clipboard status indicator, Ghostty/TUI unifier, and GNOME Shell bridge"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show live metadata for CLIPBOARD and PRIMARY (never reads contents)
    Status {
        /// Output raw JSON metadata
        #[arg(long)]
        json: bool,
    },
    /// Stream live clipboard metadata changes over D-Bus
    Watch {
        /// Output one JSON object per event
        #[arg(long)]
        json: bool,
    },
    /// Clear CLIPBOARD, PRIMARY, or both buffers
    Clear(ClearArgs),
    /// Enable, disable, toggle, or inspect optional one-way C → P plain-text mirroring
    Mirror(MirrorArgs),
    /// Unwrap multi-line TUI/terminal clipboard text into a clean single-line command
    Unwrap(UnwrapArgs),
    /// Audit desktop session, Ghostty config, wl-clipboard, shell keybinds, and extension state
    Doctor,
    /// Install the embedded GNOME Shell extension, terminal configs, and/or shell unwrap keybinds
    Install(InstallArgs),
    /// Disable and remove the ClipGuard GNOME Shell extension
    Uninstall,
}

#[derive(Args)]
struct UnwrapArgs {
    /// Join all lines with no spaces (ideal for wrapped URLs, hashes, tokens, long paths)
    #[arg(long, conflicts_with = "space")]
    tight: bool,
    /// Join all lines with a single space
    #[arg(long, conflicts_with = "tight")]
    space: bool,
    /// Read/write PRIMARY selection instead of CLIPBOARD
    #[arg(long)]
    primary: bool,
    /// Read text from stdin instead of the clipboard
    #[arg(long)]
    stdin: bool,
    /// Print unwrapped text to stdout instead of updating the clipboard
    #[arg(long)]
    stdout: bool,
    /// Leave intentional multi-line scripts (heredocs / shebangs) untouched
    #[arg(long)]
    preserve_scripts: bool,
}

#[derive(Args)]
struct ClearArgs {
    /// Clear CLIPBOARD only
    #[arg(long, conflicts_with_all = ["primary", "both"])]
    clipboard: bool,
    /// Clear PRIMARY only
    #[arg(long, conflicts_with_all = ["clipboard", "both"])]
    primary: bool,
    /// Clear both CLIPBOARD and PRIMARY (default)
    #[arg(long)]
    both: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
enum MirrorAction {
    /// Enable one-way C → P plain-text mirroring (PRIMARY never overwrites C; skips 🔒 secrets, files & images)
    On,
    /// Disable C → P mirroring (restore strict zero-read mode)
    Off,
    /// Toggle C → P mirroring on or off
    Toggle,
    /// Show current C → P mirroring state
    #[default]
    Status,
}

#[derive(Args)]
struct MirrorArgs {
    /// Action to perform: on, off, toggle, or status
    #[arg(value_enum, default_value_t = MirrorAction::Status)]
    action: MirrorAction,
}

#[derive(Args)]
struct InstallArgs {
    /// Install the GNOME Shell 51 extension
    #[arg(long)]
    extension: bool,
    /// Apply unified clipboard settings to ~/.config/ghostty/config (with backup)
    #[arg(long)]
    ghostty: bool,
    /// Apply unified clipboard settings to ~/.config/terminator/config (with backup)
    #[arg(long)]
    terminator: bool,
    /// Install Alt+V / Alt+Shift+V unwrapped-paste shell keybinds (bash/zsh/fish, with backup)
    #[arg(long)]
    shell: bool,
    /// Target shell for --shell (defaults to $SHELL)
    #[arg(long, value_enum, default_value_t = ShellTarget::Auto)]
    shell_target: ShellTarget,
    /// Install the GNOME Shell extension, Ghostty config, Terminator config, and shell keybinds
    #[arg(long)]
    all: bool,
    /// Enable optional one-way C → P plain-text clipboard mirroring (skips 🔒 secrets, files & images)
    #[arg(long, conflicts_with = "no_mirror")]
    mirror: bool,
    /// Disable C → P clipboard mirroring (strict zero-read default)
    #[arg(long)]
    no_mirror: bool,
    /// Ghostty copy-on-select behavior
    #[arg(long, value_enum, default_value_t = CopyOnSelect::Both)]
    copy_on_select: CopyOnSelect,
    /// Ghostty right-click behavior (default disables right-click paste)
    #[arg(long, value_enum, default_value_t = RightClickAction::ContextMenu)]
    right_click: RightClickAction,
    /// Ghostty middle-click behavior (default pastes from CLIPBOARD)
    #[arg(long, value_enum, default_value_t = MiddleClickAction::ClipboardPaste)]
    middle_click: MiddleClickAction,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Status { json } => {
            let snap = dbus::fetch_status().await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&snap)?);
            } else {
                println!("{}", snap.render_human());
            }
        }
        Commands::Watch { json } => {
            dbus::watch_changes(json).await?;
        }
        Commands::Clear(args) => {
            let target = if args.clipboard {
                "clipboard"
            } else if args.primary {
                "primary"
            } else {
                "both"
            };
            let ok = dbus::clear_buffer(target).await?;
            if ok {
                println!("Cleared {target}.");
            }
        }
        Commands::Mirror(args) => {
            match args.action {
                MirrorAction::Status => {
                    let enabled = match dbus::fetch_status().await {
                        Ok(snap) => snap.mirror_enabled,
                        Err(_) => install::read_mirror_config(),
                    };
                    if enabled {
                        println!(
                            "Clipboard mirror (C → P): enabled (one-way C → P; PRIMARY never overwrites C; 🔒 secrets, files & images skipped)."
                        );
                    } else {
                        println!("Clipboard mirror (C → P): disabled (strict zero-read).");
                    }
                }
                MirrorAction::On | MirrorAction::Off | MirrorAction::Toggle => {
                    let target = match args.action {
                        MirrorAction::On => true,
                        MirrorAction::Off => false,
                        MirrorAction::Toggle => match dbus::fetch_status().await {
                            Ok(snap) => !snap.mirror_enabled,
                            Err(_) => !install::read_mirror_config(),
                        },
                        MirrorAction::Status => unreachable!(),
                    };
                    apply_mirror_setting(target).await?;
                }
            }
        }
        Commands::Unwrap(args) => {
            let mode = if args.tight {
                UnwrapMode::Tight
            } else if args.space {
                UnwrapMode::Space
            } else {
                UnwrapMode::Smart
            };
            unwrap::run_unwrap(UnwrapOptions {
                mode,
                primary: args.primary,
                stdin: args.stdin,
                stdout: args.stdout,
                preserve_scripts: args.preserve_scripts,
            })?;
        }
        Commands::Doctor => {
            doctor::print_doctor();
        }
        Commands::Install(args) => {
            let any_selected = args.extension || args.ghostty || args.terminator || args.shell;
            let do_ext = args.all || args.extension || !any_selected;
            let do_ghostty = args.all || args.ghostty;
            let do_terminator = args.all || args.terminator;
            let do_shell = args.all || args.shell;
            let opts = GhosttyOptions {
                copy_on_select: args.copy_on_select,
                right_click: args.right_click,
                middle_click: args.middle_click,
            };
            if do_ext {
                install::install_extension()?;
            }
            if do_ghostty {
                install::install_ghostty_config(opts)?;
            }
            if do_terminator {
                install::install_terminator_config(TerminatorOptions::from(opts))?;
            }
            if do_shell {
                install::install_shell_keybind(args.shell_target)?;
            }
            if args.mirror {
                apply_mirror_setting(true).await?;
            } else if args.no_mirror {
                apply_mirror_setting(false).await?;
            }
        }
        Commands::Uninstall => {
            install::uninstall_extension()?;
        }
    }

    Ok(())
}

async fn apply_mirror_setting(enabled: bool) -> Result<()> {
    let path = install::write_mirror_config(enabled)?;
    let state_word = if enabled { "enabled" } else { "disabled" };
    match dbus::set_mirror(enabled).await {
        Ok(_) => {
            println!("Clipboard mirror (C → P): {state_word}.");
        }
        Err(_) => {
            println!(
                "Saved clipboard mirror ({state_word}) to {} (enable or reload the ClipGuard GNOME extension to apply live).",
                path.display()
            );
        }
    }
    Ok(())
}

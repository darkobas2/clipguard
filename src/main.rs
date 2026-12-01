mod dbus;
mod doctor;
mod install;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use install::{
    CopyOnSelect, GhosttyOptions, MiddleClickAction, RightClickAction, TerminatorOptions,
};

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
    /// Audit desktop session, Ghostty config, wl-clipboard, and extension state
    Doctor,
    /// Install the embedded GNOME Shell extension and/or Ghostty unified clipboard config
    Install(InstallArgs),
    /// Disable and remove the ClipGuard GNOME Shell extension
    Uninstall,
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
    /// Install the GNOME Shell extension, Ghostty config, and Terminator config
    #[arg(long)]
    all: bool,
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
        Commands::Doctor => {
            doctor::print_doctor();
        }
        Commands::Install(args) => {
            let any_selected = args.extension || args.ghostty || args.terminator;
            let do_ext = args.all || args.extension || !any_selected;
            let do_ghostty = args.all || args.ghostty;
            let do_terminator = args.all || args.terminator;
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
        }
        Commands::Uninstall => {
            install::uninstall_extension()?;
        }
    }

    Ok(())
}

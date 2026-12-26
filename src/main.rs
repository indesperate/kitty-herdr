#![forbid(unsafe_code)]

mod bar;
mod daemon;
mod hub;
mod icons;
mod install;
mod launch_pane;
mod protocol;
mod remote_file;
mod session;
mod terminal;
mod theme;
mod toast;
mod transfer;
mod vg_atlas;

use clap::{Parser, Subcommand, ValueEnum};
use std::io;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "kitty-herdr",
    version,
    about = "Native Rust Hub & Dock Bar TUI for Kitty + herdr-core"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the 2-row top os-window-dock status and tab bar.
    Bar,
    /// Run the floating Hub, Session Switcher, or Activity overlay.
    Hub {
        /// Initial floating surface to show.
        #[arg(long, value_enum, default_value_t = HubView::Sessions)]
        view: HubView,
    },
    /// Run the compact floating attention toast notification overlay.
    Toast,
    /// Run the compact per-pane floating file transfer progress card.
    Transfer,
    /// Run the floating per-pane remote file/folder action & save-path prompt card.
    RemoteFile,
    /// Run the Boss sidecar daemon owning the framed herdr-core socket, store, and snapshot engine.
    Daemon {
        /// Override herdr-core Unix socket path (used for testing).
        #[arg(long, value_name = "PATH")]
        socket: Option<PathBuf>,
        /// Optional Kitty peer-notify Unix socket for zero-polling Boss wakeups.
        #[arg(long, value_name = "PATH")]
        notify_sock: Option<PathBuf>,
    },
    /// Launch a remote herdr-core terminal pane off Kitty's GUI thread and exec `hc attach`.
    LaunchPane(launch_pane::LaunchPaneArgs),
    /// Install embedded Kitty config (kitty.conf, conf.d/) and Boss files (launch_wrapper.py, herdr/).
    Install {
        /// Target Kitty config directory (defaults to $XDG_CONFIG_HOME/kitty or ~/.config/kitty).
        #[arg(long, value_name = "DIR")]
        kitty_dir: Option<PathBuf>,
        /// Only install launch_wrapper.py and herdr/ (skip kitty.conf and conf.d/).
        #[arg(long)]
        no_config: bool,
        /// Show planned changes without writing or pruning files.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum HubView {
    #[value(alias = "inbox")]
    Activity,
    Sessions,
    Search,
}

fn main() -> io::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Bar => bar::run(),
        Command::Hub { view } => {
            let v = match view {
                HubView::Activity => protocol::HUB_VIEW_ACTIVITY,
                HubView::Sessions => protocol::HUB_VIEW_SESSIONS,
                HubView::Search => protocol::HUB_VIEW_SEARCH,
            };
            hub::run(v)
        }
        Command::Toast => toast::run(),
        Command::Transfer => transfer::run(),
        Command::RemoteFile => remote_file::run(),
        Command::Daemon {
            socket,
            notify_sock,
        } => daemon::run(socket, notify_sock),
        Command::LaunchPane(args) => launch_pane::run(args),
        Command::Install {
            kitty_dir,
            no_config,
            dry_run,
        } => install::run(kitty_dir, no_config, dry_run),
    }
}

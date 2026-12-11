mod bar;
mod hub;
mod install;
mod protocol;
mod terminal;
mod theme;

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
    /// Run the 1-row top os-window-dock status and tab bar.
    Bar,
    /// Run the floating Hub overlay (sessions, agents, machines, pane tiles).
    Hub {
        /// Initial focused section in the middle column.
        #[arg(long, value_enum, default_value_t = HubView::Inbox)]
        view: HubView,
    },
    /// Install embedded Kitty Boss files (launch_wrapper.py and herdr/) into Kitty's config dir.
    Install {
        /// Target Kitty config directory (defaults to $XDG_CONFIG_HOME/kitty or ~/.config/kitty).
        #[arg(long, value_name = "DIR")]
        kitty_dir: Option<PathBuf>,
        /// Also write conf.d/herdr.conf (omit when dotfiles already manages conf.d/herdr.conf).
        #[arg(long)]
        with_conf: bool,
        /// Show planned changes without writing or pruning files.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum HubView {
    Inbox,
    Tree,
}

fn main() -> io::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Bar => bar::run(),
        Command::Hub { view } => {
            let v = match view {
                HubView::Inbox => protocol::HUB_VIEW_INBOX,
                HubView::Tree => protocol::HUB_VIEW_TREE,
            };
            hub::run(v)
        }
        Command::Install {
            kitty_dir,
            with_conf,
            dry_run,
        } => install::run(kitty_dir, with_conf, dry_run),
    }
}

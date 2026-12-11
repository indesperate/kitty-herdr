mod bar;
mod hub;
mod protocol;
mod terminal;
mod theme;

use clap::{Parser, Subcommand, ValueEnum};
use std::io;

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
    }
}

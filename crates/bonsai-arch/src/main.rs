//! The `bonsai` command line (built as `bonsai-next` until the 1.0 switch). Each command
//! lives in `cmd/`; this file only parses arguments and maps results to exit codes:
//! 0 clean, 1 an error finding, 2 Bonsai could not run.

mod cmd;

use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "bonsai",
    version,
    about = "Architecture gate and safe refactoring"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Fail when the repository breaks its declared architecture.
    Check(cmd::check::Args),
    /// Author, prove, lock, and scaffold declarative architecture shapes.
    Blueprint {
        #[command(subcommand)]
        action: cmd::blueprint::Action,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Check(args) => cmd::check::run(&args),
        Command::Blueprint { action } => cmd::blueprint::run(action),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::from(2)
        }
    }
}

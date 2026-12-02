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
    /// Leanness and code-health signals; `--save` refreshes the ratchet baseline.
    Lean(cmd::lean::Args),
    /// Move a source file and fix every reference, verified and rolled back on failure.
    Move(cmd::mv::Args),
    /// Say which directory of its package a file belongs in (read-only).
    Place(cmd::place::Args),
    /// Propose (and with --write, apply) the moves that put files where they are coupled.
    Tidy(cmd::tidy::Args),
    /// Author, prove, lock, and scaffold declarative architecture shapes.
    Blueprint {
        #[command(subcommand)]
        action: cmd::blueprint::Action,
    },
    /// Generate `bonsai.toml` by deriving the directory capability tree.
    Init(cmd::init::Args),
    /// Render the annotated capability tree.
    Tree(cmd::tree::Args),
    /// Print subtree rollups: file counts and a relative complexity score.
    Stat(cmd::stat::Args),
    /// Run the repository's `[docs] compose` command.
    Docs(cmd::docs::Args),
    /// Stitch the Python and Rust FFI boundary (PyO3 exports to Python imports).
    Ffi(cmd::ffi::Args),
    /// Print statistics of the repository's SCIP indexes.
    Index(cmd::index::Args),
    /// Install, inspect or remove the automatic pre-commit gate.
    Hook(cmd::hook::Args),
    /// Deprecated: a dry-run `move`.
    Diff(cmd::alias::DiffArgs),
    /// Deprecated: `move` (dry run unless `--write`).
    Apply(cmd::alias::ApplyArgs),
    /// Build and query immutable, provenance-bearing repository fact snapshots.
    Graph {
        #[arg(long, default_value = ".")]
        root: std::path::PathBuf,
        #[command(subcommand)]
        action: cmd::graph::Action,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Check(args) => cmd::check::run(&args),
        Command::Lean(args) => cmd::lean::run(&args),
        Command::Move(args) => cmd::mv::run(&args),
        Command::Place(args) => cmd::place::run(&args),
        Command::Tidy(args) => cmd::tidy::run(&args),
        Command::Init(args) => cmd::init::run(&args),
        Command::Tree(args) => cmd::tree::run(&args),
        Command::Stat(args) => cmd::stat::run(&args),
        Command::Docs(args) => cmd::docs::run(&args),
        Command::Ffi(args) => cmd::ffi::run(&args),
        Command::Index(args) => cmd::index::run(&args),
        Command::Hook(args) => cmd::hook::run(&args),
        Command::Diff(args) => cmd::alias::diff(args),
        Command::Apply(args) => cmd::alias::apply(args),
        Command::Blueprint { action } => cmd::blueprint::run(action),
        Command::Graph { root, action } => {
            cmd::graph::run(&root, action).map(|()| ExitCode::SUCCESS)
        }
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::from(2)
        }
    }
}

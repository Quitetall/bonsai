//! `bonsai diff` and `bonsai apply`: the Bonsai 0.1 spellings of `move`, kept for a release.

use super::mv;
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai diff`.
#[derive(clap::Args)]
pub struct DiffArgs {
    /// The file to move.
    from: PathBuf,
    /// Where it goes.
    to: PathBuf,
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
}

/// Arguments of `bonsai apply`.
#[derive(clap::Args)]
pub struct ApplyArgs {
    /// The file to move.
    from: PathBuf,
    /// Where it goes.
    to: PathBuf,
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Apply the move (the default prints the plan and the edits).
    #[arg(long)]
    write: bool,
}

fn delegate(
    from: &std::path::Path,
    to: &std::path::Path,
    root: PathBuf,
    write: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let from = from.to_string_lossy().into_owned();
    let to = to.to_string_lossy().into_owned();
    mv::run(&mv::Args::alias(from, to, root, write))
}

/// `bonsai diff <from> <to>`: a dry-run `move`.
pub fn diff(args: DiffArgs) -> Result<ExitCode, Box<dyn std::error::Error>> {
    eprintln!("bonsai: `diff` is deprecated; use `bonsai move <from> <to>` (dry run by default)");
    delegate(&args.from, &args.to, args.root, false)
}

/// `bonsai apply <from> <to> [--write]`: `move`.
pub fn apply(args: ApplyArgs) -> Result<ExitCode, Box<dyn std::error::Error>> {
    eprintln!("bonsai: `apply` is deprecated; use `bonsai move <from> <to> [--write]`");
    delegate(&args.from, &args.to, args.root, args.write)
}

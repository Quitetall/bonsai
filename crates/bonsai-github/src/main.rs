//! The `bonsai-github` binary: `init`, `check`, `plan`, `apply`, `doctor`.

use clap::Parser;

fn main() -> anyhow::Result<()> {
    bonsai_github::cli::run(bonsai_github::cli::Cli::parse())
}

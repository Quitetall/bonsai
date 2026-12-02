//! `bonsai init`: derive `bonsai.toml` from the directory layout.

use bonsai_arch_config::{ConfigFile, CONFIG_FILE, DEFAULT_SKIP};
use bonsai_arch_lang::walk;
use bonsai_arch_model::derive::derive_config;
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai init`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Overwrite an existing bonsai.toml.
    #[arg(long)]
    force: bool,
    /// Extra directory names to skip (repeatable): vendored, scratch or sequestered trees.
    #[arg(long = "skip")]
    skip: Vec<String>,
    /// Leave out directories nested deeper than this (recorded as `max_init_depth`).
    #[arg(long)]
    max_depth: Option<usize>,
}

/// Runs `bonsai init`; refuses to overwrite `bonsai.toml` without `--force`.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let path = args.root.join(CONFIG_FILE);
    if path.exists() && !args.force {
        return Err(format!(
            "{} already exists (pass --force to overwrite)",
            path.display()
        )
        .into());
    }
    let mut skip: Vec<String> = DEFAULT_SKIP.iter().map(ToString::to_string).collect();
    skip.extend(args.skip.iter().cloned());
    let files = walk::files(&args.root, &skip);
    let config = derive_config(&files, &args.skip, args.max_depth);
    let nodes = config.nodes.len();
    ConfigFile::from_config(&path, config)?.write(&path)?;
    println!(
        "bonsai init: wrote {} with {nodes} directory node(s)",
        path.display()
    );
    println!("edit it to reparent anything (a node's `parent` is its authored home).");
    Ok(ExitCode::SUCCESS)
}

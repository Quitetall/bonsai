//! `bonsai lean`: the leanness and code-health signals, `--save` for the ratchet baseline and
//! `migrate` for rebaselining.

use super::lean_text;
use super::Format;
use bonsai_arch_config::{BaselineFile, BASELINE_FILE};
use bonsai_arch_core::Report;
use bonsai_arch_model::{Measurement, RepoModel};
use bonsai_arch_rules::{health, leanness, migrate};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Arguments of `bonsai lean`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".", global = true)]
    root: PathBuf,
    /// Write the measurement as the ratchet baseline (`bonsai.lean.json`), keeping its notes.
    #[arg(long)]
    save: bool,
    /// Ignore the analysis cache.
    #[arg(long)]
    no_cache: bool,
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
    #[command(subcommand)]
    action: Option<Action>,
}

/// Subcommands of `bonsai lean`.
#[derive(clap::Subcommand)]
pub enum Action {
    /// Rebaseline `bonsai.lean.json` to the current tree, keeping every note and listing each
    /// ceiling that would rise.
    Migrate {
        /// Print the old and new numbers without writing the file.
        #[arg(long)]
        dry_run: bool,
    },
}

/// Runs `lean`; always exit 0 unless Bonsai cannot run (the gate is `check`).
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    // No cache exists yet; the flag is accepted for compatibility.
    let _ = args.no_cache;
    let model = RepoModel::load(&args.root)?;
    let measurement = Measurement::run(&model);
    if let Some(Action::Migrate { dry_run }) = &args.action {
        return migrate_baseline(&args.root, &measurement, *dry_run);
    }
    let near = measurement.near_duplicates(&model);
    let findings = health::lean_findings(&measurement, &near);
    match args.format {
        Format::Text => lean_text::print(&measurement, &near, &findings),
        Format::Json => println!(
            "{}",
            Report::new(env!("CARGO_PKG_VERSION"), findings).to_json()
        ),
        Format::Sarif => println!(
            "{}",
            Report::new(env!("CARGO_PKG_VERSION"), findings).to_sarif(bonsai_arch_rules::REGISTRY)
        ),
    }
    if args.save {
        let path = args.root.join(BASELINE_FILE);
        let mut file = load_baseline(&path)?
            .unwrap_or_else(|| BaselineFile::new(leanness::baseline_from(&measurement.report)));
        file.baseline = leanness::baseline_from(&measurement.report);
        std::fs::write(&path, file.to_text())?;
        eprintln!("saved ratchet baseline → {BASELINE_FILE}");
    }
    Ok(ExitCode::SUCCESS)
}

/// The existing baseline file; `None` when there is none, an error when it cannot be read.
fn load_baseline(path: &Path) -> Result<Option<BaselineFile>, bonsai_arch_config::Error> {
    path.exists().then(|| BaselineFile::load(path)).transpose()
}

fn migrate_baseline(
    root: &Path,
    measurement: &Measurement,
    dry_run: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let path = root.join(BASELINE_FILE);
    let migration = migrate::migrate(load_baseline(&path)?, &measurement.report);
    println!("bonsai lean migrate — {BASELINE_FILE}");
    for change in &migration.changes {
        let old = change.old.as_deref().unwrap_or("(absent)");
        let new = change.new.as_deref().unwrap_or("(not measured)");
        let flag = if change.raises { "   RAISES" } else { "" };
        println!("  {:<17} {old:>10} -> {new:<14}{flag}", change.key);
    }
    let raised = migration.loosened().count();
    if raised > 0 {
        println!("{raised} ceiling(s) would loosen: review each before committing the file");
    }
    if dry_run {
        println!("dry run: nothing written");
    } else {
        std::fs::write(&path, migration.file.to_text())?;
        println!("wrote {BASELINE_FILE}");
    }
    Ok(ExitCode::SUCCESS)
}

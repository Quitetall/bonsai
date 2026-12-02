//! `bonsai tidy`: the moves that put every file where it is coupled.

use super::mv::{fail, options, OutFormat};
use super::place::verdict_line;
use bonsai_arch_model::RepoModel;
use bonsai_arch_refactor::tidy::{tidy, tidy_write};
use bonsai_arch_refactor::{apply, RefactorError};
use serde_json::json;
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai tidy`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Apply the proposals, one transaction each, stopping at the first failure.
    #[arg(long)]
    write: bool,
    #[arg(long, value_enum, default_value_t = OutFormat::Text)]
    format: OutFormat,
}

/// Runs `bonsai tidy`.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let options = options(false, None);
    let model = RepoModel::load(&args.root)?;
    let report = tidy(&model, &options.plan);
    let dirty = bonsai_arch_refactor::tree_status(&args.root).is_ok_and(|s| !s.trim().is_empty());
    match args.format {
        OutFormat::Text => {
            println!(
                "bonsai tidy: {} file(s) considered; graph from: {}",
                report.considered,
                report.sources.join(", ")
            );
            for p in &report.proposals {
                println!("  + {}", verdict_line(p));
            }
            for p in &report.refusals {
                println!("  - {}", verdict_line(p));
            }
            if report.proposals.is_empty() && report.refusals.is_empty() {
                println!("  nothing to move");
            }
        }
        OutFormat::Json => println!(
            "{}",
            json!({
                "ok": true,
                "considered": report.considered,
                "sources": report.sources,
                "proposals": report.proposals.iter().map(|p| json!({"from": p.op.from, "to": p.op.to})).collect::<Vec<_>>(),
                "refusals": report.refusals.iter().map(|p| json!({
                    "from": p.op.from, "to": p.op.to,
                    "reason": p.verdict.as_ref().err().map(ToString::to_string),
                })).collect::<Vec<_>>(),
            })
        ),
    }
    if !args.write {
        return Ok(ExitCode::SUCCESS);
    }
    if dirty {
        return Ok(fail(
            &RefactorError::Precondition(bonsai_arch_refactor::Precondition::DirtyTree(
                "tidy --write needs a clean tree".to_string(),
            )),
            args.format,
        ));
    }
    let mut step = |op: &bonsai_arch_refactor::MoveOp| {
        apply(&args.root, &op.from, &op.to, &options, false).map(|r| {
            println!(
                "applied {} -> {} (verified by `{}`)",
                op.from,
                op.to,
                r.applied.map_or(String::new(), |a| a.verified_by)
            );
        })
    };
    match tidy_write(&args.root, &options.plan, &mut step) {
        Ok(done) => {
            println!("tidy: applied {} move(s)", done.len());
            Ok(ExitCode::SUCCESS)
        }
        Err((done, e)) => {
            println!("tidy: applied {} move(s) before the failure", done.len());
            Ok(fail(&e, args.format))
        }
    }
}

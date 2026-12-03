//! `bonsai place`: where a file belongs, by coupling. Read-only.

use super::mv::OutFormat;
use bonsai_arch_model::RepoModel;
use bonsai_arch_refactor::place::{place, place_draft, PlaceReport};
use bonsai_arch_refactor::PlanOptions;
use serde_json::json;
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai place`.
#[derive(clap::Args)]
pub struct Args {
    /// The file to place.
    file: String,
    /// The file does not exist yet: judge it by these intended contents (a path, or `-` for
    /// stdin) instead.
    #[arg(long, value_name = "PATH")]
    draft: Option<PathBuf>,
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    #[arg(long, value_enum, default_value_t = OutFormat::Text)]
    format: OutFormat,
}

/// One line for a proposal's verdict.
pub fn verdict_line(p: &bonsai_arch_refactor::place::Proposal) -> String {
    match &p.verdict {
        Ok(()) => format!(
            "move {} {} (coupled to {} files there, {} here); preconditions hold",
            p.op.from, p.op.to, p.to_score, p.from_score
        ),
        Err(why) => format!("would move {} {}, but refused: {why}", p.op.from, p.op.to),
    }
}

fn print_text(r: &PlaceReport) {
    let a = &r.advice;
    println!("bonsai place {}", a.file);
    println!(
        "  in `{}` with {} coupled file(s); graph from: {}",
        a.current_dir,
        a.current_score,
        r.sources.join(", ")
    );
    for (dir, n) in a.ranking.iter().take(5) {
        println!("    {n:>3}  {dir}");
    }
    if let Some(why) = &a.unmeasured {
        println!("  not measured: {why}");
    }
    if r.draft {
        match &a.proposal {
            Some(dir) => {
                println!("  verdict: put it in `{dir}` instead, beside more of what it uses")
            }
            None if a.unmeasured.is_some() => {
                println!(
                    "  verdict: no evidence either way; `{}` is fine",
                    a.current_dir
                )
            }
            None => println!("  verdict: `{}` fits", a.current_dir),
        }
        return;
    }
    match &r.proposal {
        Some(p) => println!("  verdict: {}", verdict_line(p)),
        None => println!("  verdict: already in its coupled home: {}", a.current_dir),
    }
}

fn read_draft(path: &std::path::Path) -> std::io::Result<String> {
    if path.as_os_str() == "-" {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(path)
    }
}

/// Runs `bonsai place`.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let model = RepoModel::load(&args.root)?;
    let file = bonsai_arch_refactor::plan::clean_rel(&args.root, &args.file);
    let report = match &args.draft {
        Some(path) => {
            let text = read_draft(path)
                .map_err(|e| format!("reading the draft {}: {e}", path.display()))?;
            file.and_then(|f| place_draft(&model, &f, &text))
        }
        None => file.and_then(|f| place(&model, &f, &PlanOptions::default())),
    };
    match report {
        Ok(r) => {
            match args.format {
                OutFormat::Text => print_text(&r),
                OutFormat::Json => println!(
                    "{}",
                    json!({
                        "ok": true,
                        "draft": r.draft,
                        "suggested_dir": r.advice.proposal,
                        "file": r.advice.file,
                        "current_dir": r.advice.current_dir,
                        "ranking": r.advice.ranking,
                        "proposal": r.proposal.as_ref().map(|p| json!({
                            "from": p.op.from, "to": p.op.to,
                            "allowed": p.verdict.is_ok(),
                            "reason": p.verdict.as_ref().err().map(ToString::to_string),
                        })),
                        "sources": r.sources,
                    })
                ),
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => Ok(super::mv::fail(&e.into(), args.format)),
    }
}

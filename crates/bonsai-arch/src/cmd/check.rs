//! `bonsai check`: the gate.

use super::Format;
use bonsai_arch_core::Report;
use bonsai_arch_engine::DiffScope;
use bonsai_arch_model::RepoModel;
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai check`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Ignore the analysis cache.
    #[arg(long)]
    no_cache: bool,
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
    /// Judge only files staged for commit (repository-wide rules always run).
    #[arg(long)]
    staged: bool,
    /// Judge only files changed since this ref (repository-wide rules always run).
    #[arg(long)]
    since: Option<String>,
    /// Text format only: print nothing on a pass and only the violations on a failure. For
    /// hooks whose output an agent reads, so a clean commit costs nothing to read.
    #[arg(long)]
    quiet: bool,
}

/// Runs the gate; exit 1 when an error finding remains.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    // No cache exists yet; the flag is accepted for compatibility.
    let _ = args.no_cache;
    let model = RepoModel::load(&args.root)?;
    let scope = DiffScope {
        staged: args.staged,
        since: args.since.clone(),
    };
    let analysis = bonsai_arch_engine::check(&model, &scope)?;
    let failed = analysis.has_errors();
    let report = Report::new(env!("CARGO_PKG_VERSION"), analysis.findings.clone());
    match args.format {
        Format::Json => println!("{}", report.to_json()),
        Format::Sarif => println!("{}", report.to_sarif(bonsai_arch_rules::REGISTRY)),
        Format::Text if args.quiet => print_errors(&analysis),
        Format::Text => print_text(&model, &analysis),
    }
    Ok(if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn print_text(model: &RepoModel, analysis: &bonsai_arch_engine::Analysis) {
    for f in &analysis.exempted {
        println!(
            "  ~ exempted [{}] {} — {}",
            f.rule.id, f.location.file, f.message
        );
    }
    if analysis.suppressed > 0 {
        println!("  ~ {} finding(s) suppressed inline", analysis.suppressed);
    }
    let errors: Vec<_> = analysis
        .findings
        .iter()
        .filter(|f| f.severity == bonsai_arch_core::Severity::Error)
        .collect();
    for f in analysis
        .findings
        .iter()
        .filter(|f| f.severity != bonsai_arch_core::Severity::Error)
    {
        println!("  ▲ [{}] {} — {}", f.rule.id, f.location.file, f.message);
    }
    if errors.is_empty() {
        println!(
            "bonsai check: OK — {} files, every declared rule holds",
            model.files.len()
        );
    } else {
        print_errors(analysis);
    }
}

/// Prints the error findings to stderr, and nothing when there are none.
fn print_errors(analysis: &bonsai_arch_engine::Analysis) {
    let errors: Vec<_> = analysis
        .findings
        .iter()
        .filter(|f| f.severity == bonsai_arch_core::Severity::Error)
        .collect();
    if errors.is_empty() {
        return;
    }
    eprintln!("Error: bonsai check: {} violation(s)", errors.len());
    for f in errors {
        eprintln!("  ✗ [{}] {} — {}", f.rule.id, f.location.file, f.message);
    }
}

//! `bonsai move`: move a source file and fix every reference to it.

use bonsai_arch_refactor::{apply, prepare, EditSource, MoveOptions, MoveReport, RefactorError};
use serde_json::json;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

/// Output format of the refactoring commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum OutFormat {
    /// For people.
    Text,
    /// One JSON document.
    Json,
}

/// Arguments of `bonsai move`.
#[derive(clap::Args)]
pub struct Args {
    /// The file to move.
    from: String,
    /// Where it goes.
    to: String,
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Apply the move (the default prints the plan and the edits).
    #[arg(long)]
    write: bool,
    /// Command that must succeed after the move, run in the package directory.
    #[arg(long)]
    verify: Option<String>,
    /// Allow moving a module that is public API of its library crate.
    #[arg(long)]
    allow_api_change: bool,
    #[arg(long, value_enum, default_value_t = OutFormat::Text)]
    format: OutFormat,
}

impl Args {
    /// The arguments `bonsai diff` and `bonsai apply` stand for.
    pub fn alias(from: String, to: String, root: PathBuf, write: bool) -> Args {
        Args {
            from,
            to,
            root,
            write,
            verify: None,
            allow_api_change: false,
            format: OutFormat::Text,
        }
    }
}

static SIGNALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::SeqCst);
}

/// Makes SIGINT and SIGTERM raise `abort`, so a running transaction rolls back and exits.
pub fn watch_signals(abort: std::sync::Arc<AtomicBool>) {
    // SAFETY: the handler only stores into an atomic, which is async-signal-safe.
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    std::thread::spawn(move || loop {
        if SIGNALLED.load(Ordering::SeqCst) {
            abort.store(true, Ordering::SeqCst);
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    });
}

/// The options every refactoring command shares.
pub fn options(allow_api_change: bool, verify: Option<String>) -> MoveOptions {
    let mut o = MoveOptions::default();
    o.plan.allow_api_change = allow_api_change;
    o.verify = verify;
    watch_signals(o.txn.abort.clone());
    o
}

/// Prints a failure; exit 1 for a refusal or a rolled-back failure, 2 otherwise.
pub fn fail(error: &RefactorError, format: OutFormat) -> ExitCode {
    match format {
        OutFormat::Json => println!("{}", json!({ "ok": false, "error": error.to_string() })),
        OutFormat::Text => eprintln!("bonsai: {error}"),
    }
    ExitCode::from(error.exit_code())
}

fn print_text(report: &MoveReport, write: bool) {
    let p = &report.plan;
    println!(
        "bonsai move: {} -> {}  [{} package `{}`]",
        p.op.from,
        p.op.to,
        if p.rust.is_some() { "Rust" } else { "Python" },
        p.package
    );
    println!("  preconditions: all hold (clean tree, destination free, same package and role, parent module present)");
    for w in &p.warnings {
        println!("  warning: {w}");
    }
    let source = match &report.edit.source {
        EditSource::Lsp(_) => report.edit.source.to_string(),
        EditSource::Syntax => "syntax rewriter".to_string(),
    };
    println!("  edit source: {source}");
    for n in &report.notes {
        println!("    note: {n}");
    }
    println!("  edits in {} file(s):", report.edit.files.len());
    print!("{}", report.diff);
    match &report.applied {
        Some(a) => println!(
            "applied and verified by `{}`; {} file(s) changed, left unstaged for review",
            a.verified_by,
            a.touched.len()
        ),
        None if write => {}
        None => println!("dry run: pass --write to apply"),
    }
}

fn print_json(report: &MoveReport) {
    let files: Vec<_> = report
        .edit
        .files
        .iter()
        .map(|f| {
            json!({
                "file": f.file,
                "edits": f.edits.iter().map(|e| json!({
                    "start": e.start, "end": e.end, "new_text": e.new_text,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    println!(
        "{}",
        json!({
            "ok": true,
            "from": report.plan.op.from,
            "to": report.plan.op.to,
            "package": report.plan.package,
            "edit_source": report.edit.source.to_string(),
            "notes": report.notes,
            "warnings": report.plan.warnings,
            "files": files,
            "applied": report.applied.is_some(),
            "verified_by": report.applied.as_ref().map(|a| a.verified_by.clone()),
        })
    );
}

/// Runs `bonsai move`.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let options = options(args.allow_api_change, args.verify.clone());
    let result = if args.write {
        apply(&args.root, &args.from, &args.to, &options, true)
    } else {
        prepare(&args.root, &args.from, &args.to, &options, true)
    };
    match result {
        Ok(report) => {
            match args.format {
                OutFormat::Text => print_text(&report, args.write),
                OutFormat::Json => print_json(&report),
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => Ok(fail(&e, args.format)),
    }
}

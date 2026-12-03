//! Bonsai's safe refactoring engine. A move is planned against the repository model (every
//! precondition a typed refusal), its edits come from a language server or Bonsai's own
//! rewriter, and a transaction applies them, verifies the build, and restores every byte if
//! anything fails.

mod coupling;
/// Edits as data, and the producers of them.
pub mod edits;
mod error;
mod git;
/// `place`.
pub mod place;
/// The plan of a move: its preconditions.
pub mod plan;
mod plan_rust;
mod plan_ts;
/// `tidy`.
pub mod tidy;
/// The transaction: apply, verify, roll back.
pub mod txn;
mod verify;

pub use coupling::Advice;
pub use edits::lsp::{LspConfig, LspError};
pub use edits::{EditSource, FileEdit, TextEdit, WorkspaceEdit};
pub use error::{Precondition, RefactorError, ScriptRef};
pub use plan::{Language, MoveOp, Plan, PlanOptions};
pub use plan_ts::TsMove;
pub use txn::{Applied, TxnOptions};
pub use verify::VerifySpec;

use bonsai_arch_model::RepoModel;
use std::path::Path;
use std::time::Duration;

/// Whether to ask a language server for edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LspMode {
    /// Ask when the server exists; fall back to the rewriter when it does not answer.
    Auto,
    /// Never ask.
    Off,
    /// Ask, and fail (instead of falling back) when the server cannot answer.
    Require,
}

impl LspMode {
    /// From the environment: `BONSAI_REQUIRE_LSP=1`, `BONSAI_NO_LSP=1`.
    pub fn from_env() -> LspMode {
        let set = |k: &str| std::env::var(k).is_ok_and(|v| v == "1");
        if set("BONSAI_REQUIRE_LSP") {
            LspMode::Require
        } else if set("BONSAI_NO_LSP") {
            LspMode::Off
        } else {
            LspMode::Auto
        }
    }
}

/// Everything that tunes a move.
#[derive(Clone)]
pub struct MoveOptions {
    /// Relaxed preconditions.
    pub plan: PlanOptions,
    /// Language server policy.
    pub lsp: LspMode,
    /// Longest wait for a server to start and index.
    pub lsp_ready_timeout: Duration,
    /// Longest wait for the server's answer.
    pub lsp_request_timeout: Duration,
    /// An explicit verify command (`--verify`), overriding the configuration.
    pub verify: Option<String>,
    /// The transaction's abort flag and timeout.
    pub txn: TxnOptions,
}

impl Default for MoveOptions {
    fn default() -> Self {
        let secs = |k: &str, d: u64| {
            Duration::from_secs(
                std::env::var(k)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(d),
            )
        };
        MoveOptions {
            plan: PlanOptions::default(),
            lsp: LspMode::from_env(),
            lsp_ready_timeout: secs("BONSAI_LSP_READY_SECS", 120),
            lsp_request_timeout: secs("BONSAI_LSP_REQUEST_SECS", 30),
            verify: None,
            txn: TxnOptions::default(),
        }
    }
}

/// The outcome of a dry run or an applied move.
#[derive(Debug)]
pub struct MoveReport {
    /// The checked plan.
    pub plan: Plan,
    /// The edits.
    pub edit: WorkspaceEdit,
    /// Why the language server was not the source, when it was not.
    pub notes: Vec<String>,
    /// Before/after lines of every edit, rendered against the files as they were planned.
    pub diff: String,
    /// Set when the move was applied.
    pub applied: Option<Applied>,
}

fn load(root: &Path) -> Result<RepoModel, RefactorError> {
    RepoModel::load(root).map_err(|e| RefactorError::Io(e.to_string()))
}

/// Produces the edits of a planned move: the language server's when it answers with a
/// usable edit, else Bonsai's rewriter. Returns the edit and the notes on why not the server.
pub fn produce_edits(
    model: &RepoModel,
    plan: &Plan,
    options: &MoveOptions,
) -> Result<(WorkspaceEdit, Vec<String>), RefactorError> {
    let mut notes = Vec::new();
    let non_import_refs = plan.typescript.as_ref().map_or(0, |t| t.non_import_refs);
    if non_import_refs > 0 {
        notes.push(format!(
            "{non_import_refs} reference(s) outside import statements, which a language server \
             does not respell; using the syntax rewriter"
        ));
    }
    if options.lsp != LspMode::Off && non_import_refs == 0 {
        let command = edits::lsp::command_for(model, plan.language);
        let config = LspConfig {
            command,
            ready_timeout: options.lsp_ready_timeout,
            request_timeout: options.lsp_request_timeout,
        };
        match edits::lsp::rename_edits(&config, &model.root, &plan.op) {
            Ok(Some(edit)) => {
                let inside = edit.files.iter().all(|f| {
                    plan.package_root.is_empty()
                        || f.file.starts_with(&format!("{}/", plan.package_root))
                });
                let checked = match plan.language {
                    Language::TypeScript => plan_ts::check_edit(model, plan, &edit),
                    _ => Ok(()),
                };
                match (inside, checked) {
                    (true, Ok(())) => return Ok((edit, notes)),
                    (false, _) => notes.push(
                        "language server edited files outside the package; ignored".into(),
                    ),
                    (true, Err(why)) if options.lsp == LspMode::Require => {
                        return Err(RefactorError::Edit(format!(
                            "BONSAI_REQUIRE_LSP is set, and the language server's edit fails \
                             Bonsai's check: {why}"
                        )));
                    }
                    (true, Err(why)) => notes.push(format!(
                        "language server's edit fails Bonsai's check ({why}); using the syntax rewriter"
                    )),
                }
            }
            Ok(None) => notes.push("language server has no edit for this move".into()),
            Err(e) if options.lsp == LspMode::Require => {
                return Err(RefactorError::Edit(format!(
                    "BONSAI_REQUIRE_LSP is set: {e}"
                )));
            }
            Err(e) => notes.push(format!("{e}; using the syntax rewriter")),
        }
    }
    Ok((edits::syntax::syntax_edits(model, plan)?, notes))
}

/// Plans a move and produces its edits without touching anything. `repo_clean` is checked
/// first when set.
pub fn prepare(
    root: &Path,
    from: &str,
    to: &str,
    options: &MoveOptions,
    require_clean: bool,
) -> Result<MoveReport, RefactorError> {
    if require_clean {
        git::require_clean(root)?;
    }
    let model = load(root)?;
    let op = MoveOp {
        from: plan::clean_rel(root, from)?,
        to: plan::clean_rel(root, to)?,
    };
    let planned = plan::plan(&model, &op, &options.plan)?;
    let (edit, notes) = produce_edits(&model, &planned, options)?;
    let diff = render_edits(root, &edit);
    Ok(MoveReport {
        plan: planned,
        edit,
        notes,
        diff,
        applied: None,
    })
}

/// Plans, edits, moves and verifies; rolls back on any failure.
pub fn apply(
    root: &Path,
    from: &str,
    to: &str,
    options: &MoveOptions,
    require_clean: bool,
) -> Result<MoveReport, RefactorError> {
    let mut report = prepare(root, from, to, options, require_clean)?;
    let model = load(root)?;
    let mut txn = options.txn.clone();
    txn.verify = match (
        &options.verify,
        model
            .config
            .refactor
            .as_ref()
            .and_then(|r| r.verify.clone()),
    ) {
        (Some(cmd), _) => VerifySpec::Shell(cmd.clone()),
        (None, Some(cmd)) => VerifySpec::Shell(cmd),
        (None, None) => txn.verify,
    };
    report.applied = Some(txn::execute(root, &report.plan, &report.edit, &txn)?);
    Ok(report)
}

/// `git status --porcelain` of `root`, to tell whether the tree is clean.
pub fn tree_status(root: &Path) -> Result<String, Precondition> {
    git::status(root)
}

/// The file text a dry run shows: every edited file's before/after lines.
fn render_edits(root: &Path, edit: &WorkspaceEdit) -> String {
    edit.files
        .iter()
        .filter_map(|f| {
            let text = std::fs::read_to_string(root.join(&f.file)).ok()?;
            Some(edits::render_diff(&f.file, &text, &f.edits))
        })
        .collect()
}

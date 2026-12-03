//! `place`: where a file belongs. Read-only; the same oracle `tidy` uses.

use crate::coupling::{self, Advice, Edges};
use crate::error::Precondition;
use crate::plan::{plan, MoveOp, PlanOptions};
use bonsai_arch_lang::FileRole;
use bonsai_arch_model::RepoModel;

/// A proposed move and the verdict of the preconditions on it.
#[derive(Debug, Clone)]
pub struct Proposal {
    /// The move.
    pub op: MoveOp,
    /// Neighbours in the destination directory.
    pub to_score: usize,
    /// Neighbours in the current directory.
    pub from_score: usize,
    /// `Ok` when every precondition holds, else the first one that does not.
    pub verdict: Result<(), Precondition>,
}

/// The answer of `place`.
#[derive(Debug, Clone)]
pub struct PlaceReport {
    /// The coupling ranking.
    pub advice: Advice,
    /// The move the ranking suggests, checked, if it suggests one.
    pub proposal: Option<Proposal>,
    /// What the dependency graph was built from.
    pub sources: Vec<&'static str>,
    /// The file does not exist yet; the advice comes from its draft contents.
    pub draft: bool,
}

/// Production source files that tidy and place consider (crate roots, `__init__`, `index`
/// files and package entry points are part of their package's skeleton, not placed).
pub fn movable(model: &RepoModel) -> Vec<String> {
    let rs = model
        .rust()
        .files
        .values()
        .filter(|f| f.role == FileRole::Source && f.package.is_some())
        .map(|f| f.path.clone())
        .filter(|p| {
            !matches!(
                p.rsplit('/').next().unwrap_or(p),
                "mod.rs" | "lib.rs" | "main.rs" | "build.rs"
            )
        });
    let py = model
        .python()
        .files
        .values()
        .filter(|f| f.role == FileRole::Source && f.project.is_some())
        .map(|f| f.path.clone())
        .filter(|p| p.rsplit('/').next() != Some("__init__.py"));
    let ts = model.typescript();
    let entry: std::collections::BTreeSet<&String> =
        ts.packages.iter().flat_map(|p| &p.entry_files).collect();
    let scripts = ts
        .files
        .values()
        .filter(|f| f.role == FileRole::Source && f.package.is_some())
        .filter(|f| crate::plan_ts::is_script(&f.path) && crate::plan::stem(&f.path) != "index")
        .filter(|f| !entry.contains(&f.path))
        .map(|f| f.path.clone());
    let mut all: Vec<String> = rs.chain(py).chain(scripts).collect();
    all.sort();
    all
}

/// The checked proposal for `file`, if the ranking has one.
pub fn propose(
    model: &RepoModel,
    edges: &Edges,
    file: &str,
    options: &PlanOptions,
) -> Option<(Advice, Option<Proposal>)> {
    let advice = coupling::advise(model, edges, file)?;
    let proposal = advice.proposal.as_ref().map(|dir| {
        let name = file.rsplit('/').next().unwrap_or(file);
        let to = if dir.is_empty() {
            name.to_string()
        } else {
            format!("{dir}/{name}")
        };
        let op = MoveOp {
            from: file.to_string(),
            to,
        };
        let verdict = plan(model, &op, options).map(|_| ());
        Proposal {
            to_score: advice.ranking.first().map_or(0, |r| r.1),
            from_score: advice.current_score,
            op,
            verdict,
        }
    });
    Some((advice, proposal))
}

/// `place <file>`: rank the directories of the file's package by coupling.
pub fn place(
    model: &RepoModel,
    file: &str,
    options: &PlanOptions,
) -> Result<PlaceReport, Precondition> {
    if !model.files.iter().any(|f| f == file) {
        return Err(Precondition::SourceMissing(file.to_string()));
    }
    let (edges, sources) = coupling::edges(model);
    let (advice, proposal) = propose(model, &edges, file, options)
        .ok_or_else(|| Precondition::UnsupportedLanguage(file.to_string()))?;
    Ok(PlaceReport {
        advice,
        proposal,
        sources,
        draft: false,
    })
}

/// `place <file> --draft`: where a file that does not exist yet belongs, judged by what
/// `text`, its intended contents, imports. `advice.proposal` names a better directory when
/// one holds clearly more of what the draft uses.
pub fn place_draft(model: &RepoModel, file: &str, text: &str) -> Result<PlaceReport, Precondition> {
    if model.files.iter().any(|f| f == file) || model.root.join(file).exists() {
        return Err(Precondition::DestinationExists(file.to_string()));
    }
    let script = crate::plan_ts::is_script(file);
    if !(file.ends_with(".rs") || file.ends_with(".py") || script) {
        return Err(Precondition::UnsupportedLanguage(file.to_string()));
    }
    let advice = coupling::advise_draft(model, file, text)
        .ok_or_else(|| Precondition::NoPackage(file.to_string()))?;
    let sources = vec![if file.ends_with(".rs") {
        "rust-syntax"
    } else if script {
        "typescript-imports"
    } else {
        "python-imports"
    }];
    Ok(PlaceReport {
        advice,
        proposal: None,
        sources,
        draft: true,
    })
}

//! The transaction: check the edits, apply them, move the file with no overwrite, verify,
//! and on any failure put every byte back and prove it.

use crate::edits::{apply_edits, check_edits, hash, WorkspaceEdit};
use crate::error::{Precondition, RefactorError};
use crate::git;
use crate::plan::Plan;
use crate::verify::{Verifier, VerifyFailure, VerifySpec};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How a transaction runs.
#[derive(Clone)]
pub struct TxnOptions {
    /// The check that must pass.
    pub verify: VerifySpec,
    /// Raised (by a signal handler) to stop and roll back.
    pub abort: Arc<AtomicBool>,
    /// Longest the check may run.
    pub verify_timeout: Duration,
}

impl Default for TxnOptions {
    fn default() -> Self {
        TxnOptions {
            verify: VerifySpec::Default,
            abort: Arc::new(AtomicBool::new(false)),
            verify_timeout: Duration::from_secs(1800),
        }
    }
}

/// A committed move.
#[derive(Debug)]
pub struct Applied {
    /// What verified it.
    pub verified_by: String,
    /// Files whose content changed (at their post-move paths), the moved file included.
    pub touched: Vec<String>,
}

struct Saved {
    bytes: Vec<u8>,
    perms: fs::Permissions,
}

fn in_package(plan: &Plan, file: &str) -> bool {
    plan.package_root.is_empty() || file.starts_with(&format!("{}/", plan.package_root))
}

fn aborted(abort: &AtomicBool) -> Result<(), RefactorError> {
    if abort.load(Ordering::SeqCst) {
        Err(RefactorError::Interrupted)
    } else {
        Ok(())
    }
}

/// Applies `edit` and the move of `plan` under `root`; on any failure the tree is restored
/// byte for byte and the restoration is proven against `git status` and file hashes.
pub fn execute(
    root: &Path,
    plan: &Plan,
    edit: &WorkspaceEdit,
    options: &TxnOptions,
) -> Result<Applied, RefactorError> {
    let (from, to) = (&plan.op.from, &plan.op.to);

    // Check everything before writing anything.
    let mut saved: BTreeMap<String, Saved> = BTreeMap::new();
    let mut updated: BTreeMap<String, String> = BTreeMap::new();
    let mut targets: Vec<&str> = edit.files.iter().map(|f| f.file.as_str()).collect();
    if !targets.contains(&from.as_str()) {
        targets.push(from);
    }
    for file in targets {
        if !in_package(plan, file) {
            return Err(RefactorError::Edit(format!(
                "`{file}` is outside package `{}`",
                plan.package
            )));
        }
        let path = root.join(file);
        let bytes = fs::read(&path).map_err(|e| RefactorError::Edit(format!("`{file}`: {e}")))?;
        let perms = fs::metadata(&path)?.permissions();
        if let Some(fe) = edit.files.iter().find(|f| f.file == *file) {
            if fe.file == *to {
                return Err(RefactorError::Edit(
                    "an edit targets the destination".into(),
                ));
            }
            if hash(&bytes) != fe.before_hash {
                return Err(RefactorError::Edit(format!(
                    "`{file}` changed since the edit was planned"
                )));
            }
            let text = String::from_utf8(bytes.clone())
                .map_err(|_| RefactorError::Edit(format!("`{file}` is not UTF-8")))?;
            check_edits(file, &text, &fe.edits)?;
            updated.insert(file.to_string(), apply_edits(&text, &fe.edits));
        }
        saved.insert(file.to_string(), Saved { bytes, perms });
    }
    let status_before = git::status(root)?;
    let hashes_before: BTreeMap<&String, String> =
        saved.iter().map(|(f, s)| (f, hash(&s.bytes))).collect();
    let after_path = |f: &str| if f == from { to.clone() } else { f.to_string() };
    let touched_before: Vec<String> = saved.keys().cloned().collect();
    let touched_after: Vec<String> = saved.keys().map(|f| after_path(f)).collect();
    let verifier = Verifier {
        root,
        plan,
        spec: &options.verify,
        abort: &options.abort,
        timeout: options.verify_timeout,
    };
    verifier
        .ready(&touched_after)
        .map_err(|why| RefactorError::Precondition(Precondition::NoVerifier(why)))?;
    let baseline = verifier.baseline(&touched_before);

    // Apply.
    let mut created_dest = false;
    let mut created_dirs: Vec<PathBuf> = Vec::new();
    let result = (|| -> Result<String, RefactorError> {
        aborted(&options.abort)?;
        for (file, text) in updated.iter().filter(|(f, _)| *f != from) {
            fs::write(root.join(file), text)?;
        }
        let dest = root.join(to);
        let mut missing = Vec::new();
        let mut dir = dest.parent().map(Path::to_path_buf);
        while let Some(d) = dir.filter(|d| !d.exists()) {
            missing.push(d.clone());
            dir = d.parent().map(Path::to_path_buf);
        }
        for d in missing.into_iter().rev() {
            fs::create_dir(&d)?;
            created_dirs.push(d);
        }
        let content = updated
            .get(from)
            .map(|t| t.clone().into_bytes())
            .unwrap_or_else(|| saved[from].bytes.clone());
        // `create_new` fails when the destination exists: a move never overwrites.
        let mut out = fs::File::create_new(&dest).map_err(|e| {
            RefactorError::Precondition(Precondition::DestinationExists(format!("{to} ({e})")))
        })?;
        created_dest = true;
        out.write_all(&content)?;
        out.set_permissions(saved[from].perms.clone())?;
        out.sync_all()?;
        drop(out);
        fs::remove_file(root.join(from))?;
        aborted(&options.abort)?;
        match verifier.run(&touched_after, &baseline) {
            Ok(ran) => Ok(ran),
            Err(VerifyFailure::Aborted) => Err(RefactorError::Interrupted),
            Err(VerifyFailure::Failed { command, output }) => {
                Err(RefactorError::VerifyFailed { command, output })
            }
        }
    })();

    match result {
        Ok(verified_by) => Ok(Applied {
            verified_by,
            touched: touched_after,
        }),
        Err(error) => {
            roll_back(root, to, &saved, created_dest, &created_dirs)?;
            prove_restored(root, &status_before, &hashes_before, &saved)?;
            Err(error)
        }
    }
}

fn roll_back(
    root: &Path,
    to: &str,
    saved: &BTreeMap<String, Saved>,
    created_dest: bool,
    created_dirs: &[PathBuf],
) -> Result<(), RefactorError> {
    let mut problems = Vec::new();
    if created_dest {
        if let Err(e) = fs::remove_file(root.join(to)) {
            if e.kind() != std::io::ErrorKind::NotFound {
                problems.push(format!("remove {to}: {e}"));
            }
        }
    }
    for dir in created_dirs.iter().rev() {
        if let Err(e) = fs::remove_dir(dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                problems.push(format!("remove dir {}: {e}", dir.display()));
            }
        }
    }
    for (file, original) in saved {
        let path = root.join(file);
        let restored = fs::write(&path, &original.bytes)
            .and_then(|()| fs::set_permissions(&path, original.perms.clone()));
        if let Err(e) = restored {
            problems.push(format!("restore {file}: {e}"));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(RefactorError::RollbackIncomplete(problems.join("; ")))
    }
}

fn prove_restored(
    root: &Path,
    status_before: &str,
    hashes_before: &BTreeMap<&String, String>,
    saved: &BTreeMap<String, Saved>,
) -> Result<(), RefactorError> {
    let mut problems = Vec::new();
    for file in saved.keys() {
        let now = fs::read(root.join(file)).map(|b| hash(&b));
        if now.as_ref().ok() != hashes_before.get(file) {
            problems.push(format!("{file} differs from its original"));
        }
    }
    match git::status(root) {
        Ok(now) if now == status_before => {}
        Ok(now) => problems.push(format!(
            "git status changed: before {status_before:?}, after {now:?}"
        )),
        Err(e) => problems.push(e.to_string()),
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(RefactorError::RollbackIncomplete(problems.join("; ")))
    }
}

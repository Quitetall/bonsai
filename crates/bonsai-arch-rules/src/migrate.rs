//! `lean migrate`: rebaselining for a new measurement, never silently looser.

use crate::leanness::baseline_from;
use bonsai_arch_config::{BaselineFile, LeanBaseline};
use bonsai_arch_model::LeanReport;

/// How one key of the baseline changes.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyChange {
    /// The key.
    pub key: &'static str,
    /// The committed value; `None` when the file had no such key.
    pub old: Option<String>,
    /// The value after migration; `None` when the signal was not measured.
    pub new: Option<String>,
    /// The migration makes the gate looser on this key.
    pub raises: bool,
}

/// The migrated baseline file and what changed in it.
#[derive(Debug, Clone)]
pub struct Migration {
    /// The file to write: notes untouched, numbers migrated.
    pub file: BaselineFile,
    /// One entry per owned key.
    pub changes: Vec<KeyChange>,
}

impl Migration {
    /// Keys whose ceiling rises (or whose floor drops).
    pub fn loosened(&self) -> impl Iterator<Item = &KeyChange> {
        self.changes.iter().filter(|c| c.raises)
    }
}

/// Migrates `existing` (or a fresh file) to `report`. A key the current tree cannot measure
/// keeps its committed value.
pub fn migrate(existing: Option<BaselineFile>, report: &LeanReport) -> Migration {
    let target = baseline_from(report);
    let old: Option<LeanBaseline> = existing.as_ref().map(|f| f.baseline.clone());
    let mut file = existing.unwrap_or_else(|| BaselineFile::new(target.clone()));
    let mut next = target.clone();
    next.max_dead = target.max_dead.or(old.as_ref().and_then(|o| o.max_dead));
    next.max_misplaced = target
        .max_misplaced
        .or(old.as_ref().and_then(|o| o.max_misplaced));
    let mut changes = vec![KeyChange {
        key: "min_score",
        old: old.as_ref().map(|o| format!("{:.4}", o.min_score)),
        new: Some(format!("{:.4}", next.min_score)),
        raises: old
            .as_ref()
            .is_some_and(|o| next.min_score + 1e-9 < o.min_score),
    }];
    let mut ceiling = |key, old: Option<usize>, new: Option<usize>| {
        changes.push(KeyChange {
            key,
            old: old.map(|v| v.to_string()),
            new: new.map(|v| v.to_string()),
            raises: matches!((old, new), (Some(o), Some(n)) if n > o),
        });
    };
    ceiling(
        "max_dup_files",
        old.as_ref().map(|o| o.max_dup_files),
        Some(next.max_dup_files),
    );
    ceiling(
        "max_empty_dirs",
        old.as_ref().map(|o| o.max_empty_dirs),
        Some(next.max_empty_dirs),
    );
    ceiling(
        "max_dead",
        old.as_ref().and_then(|o| o.max_dead),
        next.max_dead,
    );
    ceiling(
        "max_misplaced",
        old.as_ref().and_then(|o| o.max_misplaced),
        next.max_misplaced,
    );
    ceiling(
        "max_clone_copies",
        old.as_ref().and_then(|o| o.max_clone_copies),
        next.max_clone_copies,
    );
    file.baseline = next;
    Migration { file, changes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const OLD: &str = "{\n  \"min_score\": 0.99,\n  \"max_dup_files\": 3,\n  \"_why\": \"kept\",\n  \"max_empty_dirs\": 0,\n  \"max_dead\": 5\n}\n";

    #[test]
    fn notes_survive_and_every_rise_is_listed() {
        let old = BaselineFile::parse_at(Path::new("b"), OLD).unwrap();
        let mut report = LeanReport {
            files: 100,
            composites: 10,
            clone_copies: 4,
            ..LeanReport::default()
        };
        report.empty_dirs = vec!["x".into()];
        let m = migrate(Some(old), &report);
        let raised: Vec<_> = m.loosened().map(|c| c.key).collect();
        assert_eq!(raised, ["min_score", "max_empty_dirs"]);
        let text = m.file.to_text();
        assert!(text.contains("\"_why\": \"kept\""), "{text}");
        assert!(
            text.contains("\"max_dead\": 5"),
            "unmeasured key kept: {text}"
        );
        assert!(text.contains("\"max_clone_copies\": 4"), "{text}");
        assert!(text.ends_with("}\n"));
        let clone = m
            .changes
            .iter()
            .find(|c| c.key == "max_clone_copies")
            .unwrap();
        assert_eq!(
            (clone.old.as_deref(), clone.new.as_deref()),
            (None, Some("4"))
        );
        assert!(!clone.raises, "a new ceiling is not a loosened one");
    }
}

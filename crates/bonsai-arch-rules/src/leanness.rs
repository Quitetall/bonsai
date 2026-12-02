//! The structure rules: the capability tree stays consistent (`tree-invariant`) and the
//! committed leanness ceilings hold (`leanness-ratchet`).
//!
//! The ratchet is opt-in: it runs only when `bonsai.lean.json` exists at the root. Dead code
//! needs a SCIP symbol analysis that is not wired yet, so it is left unmeasured and its
//! ceiling is not enforced; misplacement is measured when the repository has an index.

use crate::registry::{LEANNESS_RATCHET, TREE_INVARIANT};
use bonsai_arch_config::{BaselineFile, LeanBaseline, BASELINE_FILE};
use bonsai_arch_core::{Finding, Location};
use bonsai_arch_model::{LeanReport, Measurement, RepoModel};

/// One `tree-invariant` finding per violation of the capability tree.
pub fn tree_invariant(model: &RepoModel) -> Vec<Finding> {
    model
        .capability_tree()
        .check()
        .into_iter()
        .map(|e| Finding::new(&TREE_INVARIANT, e, Location::file(BASELINE_FILE)))
        .collect()
}

/// One `leanness-ratchet` finding per ceiling the repository has regressed past. Empty when
/// there is no baseline file; an unreadable or malformed baseline is an error.
pub fn leanness_ratchet(model: &RepoModel) -> Result<Vec<Finding>, bonsai_arch_config::Error> {
    let path = model.root.join(BASELINE_FILE);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let baseline = BaselineFile::load(&path)?.baseline;
    let report = Measurement::run(model).report;
    Ok(regressions(&baseline, &report)
        .into_iter()
        .map(|m| Finding::new(&LEANNESS_RATCHET, m, Location::file(BASELINE_FILE)))
        .collect())
}

/// The baseline that holds `report` exactly: what `lean --save` writes. A signal that was not
/// measured gets no ceiling.
pub fn baseline_from(report: &LeanReport) -> LeanBaseline {
    LeanBaseline {
        min_score: report.score(),
        max_dup_files: report.dup_files(),
        max_empty_dirs: report.empty_dirs.len(),
        max_dead: report.dead_code,
        max_misplaced: report.misplaced,
        max_clone_copies: Some(report.clone_copies),
    }
}

/// The ceilings `report` exceeds, as messages. A ceiling is enforced only when it and its
/// measurement both exist.
pub fn regressions(baseline: &LeanBaseline, report: &LeanReport) -> Vec<String> {
    let mut out = Vec::new();
    // The epsilon keeps float noise from tripping the gate.
    if report.score() + 1e-9 < baseline.min_score {
        out.push(format!(
            "leanness score {:.4} < baseline {:.4}",
            report.score(),
            baseline.min_score
        ));
    }
    if report.dup_files() > baseline.max_dup_files {
        out.push(format!(
            "duplicate files {} > baseline {}",
            report.dup_files(),
            baseline.max_dup_files
        ));
    }
    if report.empty_dirs.len() > baseline.max_empty_dirs {
        out.push(format!(
            "empty dirs {} > baseline {}",
            report.empty_dirs.len(),
            baseline.max_empty_dirs
        ));
    }
    if let (Some(cur), Some(max)) = (report.dead_code, baseline.max_dead) {
        if cur > max {
            out.push(format!("dead symbols {cur} > baseline {max}"));
        }
    }
    if let (Some(cur), Some(max)) = (report.misplaced, baseline.max_misplaced) {
        if cur > max {
            out.push(format!("misplaced files {cur} > baseline {max}"));
        }
    }
    if let Some(max) = baseline.max_clone_copies {
        if report.clone_copies > max {
            out.push(format!(
                "redundant function copies {} > baseline {max}",
                report.clone_copies
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bonsai_arch_model::DupGroup;
    use std::fs;

    fn baseline(min_score: f64, dup: usize, empty: usize) -> LeanBaseline {
        LeanBaseline {
            min_score,
            max_dup_files: dup,
            max_empty_dirs: empty,
            max_dead: None,
            max_misplaced: None,
            max_clone_copies: None,
        }
    }

    fn report(files: usize, dup_copies: usize, empty: usize) -> LeanReport {
        LeanReport {
            files,
            composites: 10,
            empty_dirs: (0..empty).map(|i| format!("d{i}")).collect(),
            dup_groups: if dup_copies == 0 {
                Vec::new()
            } else {
                vec![DupGroup {
                    files: (0..=dup_copies).map(|i| format!("f{i}")).collect(),
                    loc: 1,
                }]
            },
            ..LeanReport::default()
        }
    }

    #[test]
    fn a_held_baseline_has_no_regressions() {
        let r = report(10, 1, 1);
        assert!(regressions(&baseline(r.score(), 1, 1), &r).is_empty());
    }

    #[test]
    fn each_ceiling_has_its_message() {
        let r = report(10, 2, 3);
        let msgs = regressions(&baseline(1.0, 1, 0), &r);
        assert_eq!(
            msgs,
            [
                "leanness score 0.7700 < baseline 1.0000",
                "duplicate files 2 > baseline 1",
                "empty dirs 3 > baseline 0",
            ]
        );
    }

    #[test]
    fn the_clone_ceiling_is_enforced_only_when_present() {
        let mut r = report(10, 0, 0);
        r.clone_copies = 3;
        let mut b = baseline(0.0, 99, 99);
        assert!(regressions(&b, &r).is_empty());
        b.max_clone_copies = Some(2);
        assert_eq!(
            regressions(&b, &r),
            ["redundant function copies 3 > baseline 2"]
        );
        b.max_clone_copies = Some(3);
        assert!(regressions(&b, &r).is_empty());
    }

    #[test]
    fn float_noise_below_the_epsilon_passes() {
        let r = report(10, 1, 0);
        assert!(regressions(&baseline(r.score() + 5e-10, 1, 0), &r).is_empty());
        assert_eq!(regressions(&baseline(r.score() + 2e-9, 1, 0), &r).len(), 1);
    }

    #[test]
    fn unmeasured_ceilings_are_not_enforced() {
        let mut b = baseline(0.0, 99, 99);
        b.max_dead = Some(0);
        b.max_misplaced = Some(0);
        assert!(regressions(&b, &report(10, 0, 0)).is_empty());
        let mut r = report(10, 0, 0);
        r.dead_code = Some(1);
        r.misplaced = Some(2);
        assert_eq!(
            regressions(&b, &r),
            [
                "dead symbols 1 > baseline 0",
                "misplaced files 2 > baseline 0"
            ]
        );
    }

    fn model_with(
        baseline_text: Option<&str>,
        files: &[(&str, &str)],
    ) -> (tempfile::TempDir, RepoModel) {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let p = dir.path().join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
        if let Some(text) = baseline_text {
            fs::write(dir.path().join(BASELINE_FILE), text).unwrap();
        }
        let model = RepoModel::load(dir.path()).unwrap();
        (dir, model)
    }

    #[test]
    fn note_keys_are_ignored_and_a_regression_is_found() {
        let (_d, model) = model_with(
            Some(
                "{\"_why\": \"x\", \"min_score\": 1.0, \"max_dup_files\": 0, \"max_empty_dirs\": 0}",
            ),
            &[("a.txt", "same\n"), ("b.txt", "same\n")],
        );
        let found = leanness_ratchet(&model).unwrap();
        let msgs: Vec<_> = found.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            msgs,
            [
                "leanness score 0.7667 < baseline 1.0000",
                "duplicate files 1 > baseline 0"
            ]
        );
        assert!(found.iter().all(|f| f.location.file == BASELINE_FILE));
    }

    #[test]
    fn no_baseline_means_no_ratchet() {
        let (_d, model) = model_with(None, &[("a.txt", "same\n"), ("b.txt", "same\n")]);
        assert!(leanness_ratchet(&model).unwrap().is_empty());
    }

    #[test]
    fn a_malformed_baseline_is_an_error() {
        let (_d, model) = model_with(Some("{\"min_score\": 1.0}"), &[("a.txt", "a\n")]);
        let err = leanness_ratchet(&model).unwrap_err();
        assert!(err.to_string().contains(BASELINE_FILE), "{err}");
    }

    #[test]
    fn a_broken_tree_is_a_finding_at_the_baseline_file() {
        let (_d, model) = model_with(
            None,
            &[("bonsai.toml", "[[node]]\nid = \"a\"\nparent = \"ghost\"\n")],
        );
        let found = tree_invariant(&model);
        let msgs: Vec<_> = found.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            msgs,
            [
                "a: parent 'ghost' missing",
                "a: not reachable from root '.'"
            ]
        );
        assert_eq!(found[0].location.file, BASELINE_FILE);
    }
}

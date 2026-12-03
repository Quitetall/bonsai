//! The findings of `lean`: duplication, clones, dead code, misplacement, cycles, forgotten
//! code and the disclosure of what was not measured.

use crate::registry::{
    CLONE_FUNCTION, COVERAGE_UNMEASURED, DEAD_CODE, DUPLICATE, EMPTY_DIR, FORGOTTEN_UNDOC,
    FORGOTTEN_UNWIRED, MISPLACED, NEAR_DUPLICATE, STRUCTURE_CYCLE,
};
use bonsai_arch_core::{Finding, Location};
use bonsai_arch_lang::ItemKind;
use bonsai_arch_model::near::NearDup;
use bonsai_arch_model::Measurement;

/// Every finding of `measurement` and `near`, grouped by family in the order `lean` prints.
pub fn lean_findings(measurement: &Measurement, near: &[NearDup]) -> Vec<Finding> {
    let mut out = Vec::new();
    clones(measurement, &mut out);
    duplicates(measurement, near, &mut out);
    out.extend(measurement.report.empty_dirs.iter().map(|d| {
        Finding::new(
            &EMPTY_DIR,
            "empty directory (no tracked files)",
            Location::file(d.clone()),
        )
        .with_fix("remove it, or populate it")
    }));
    structure(measurement, &mut out);
    forgotten(measurement, &mut out);
    coverage(measurement, &mut out);
    out
}

fn clones(m: &Measurement, out: &mut Vec<Finding>) {
    for group in &m.clones {
        let (first, rest) = group.sites.split_first().expect("a group has two sites");
        out.push(
            Finding::new(
                &CLONE_FUNCTION,
                format!(
                    "`{}` ({} lines) is copied {} times",
                    first.name,
                    group.lines,
                    group.sites.len()
                ),
                Location::at(first.file.clone(), first.line),
            )
            .with_related(
                rest.iter()
                    .map(|s| Location::at(s.file.clone(), s.line))
                    .collect(),
            )
            .with_fix("extract the shared function to one home and call it from each site"),
        );
    }
}

fn duplicates(m: &Measurement, near: &[NearDup], out: &mut Vec<Finding>) {
    for g in &m.report.dup_groups {
        out.push(
            Finding::new(
                &DUPLICATE,
                format!(
                    "{} byte-identical copies ({} lines each)",
                    g.files.len(),
                    g.loc
                ),
                Location::file(g.files[0].clone()),
            )
            .with_related(g.files[1..].iter().map(Location::file).collect())
            .with_fix(
                "keep one copy, or list the file under `[health] allow_duplicates` if the copies are required",
            ),
        );
    }
    for pair in near {
        out.push(
            Finding::new(
                &NEAR_DUPLICATE,
                format!("{:.0}% similar to {}", pair.similarity * 100.0, pair.b),
                Location::file(pair.a.clone()),
            )
            .with_related(vec![Location::file(pair.b.clone())])
            .with_fix("reconcile the copies or extract the shared part"),
        );
    }
}

fn structure(m: &Measurement, out: &mut Vec<Finding>) {
    for item in m.dead.iter().flatten() {
        let finding = if item.internal_api {
            Finding::new(
                &DEAD_CODE,
                format!(
                    "`{}` is public, but its crate is `publish = false` and nothing in the \
                     repository uses it",
                    item.name
                ),
                Location::at(item.file.clone(), item.line),
            )
            .with_fix(
                "remove it, or record why it is kept with `#[allow(dead_code)]` and a comment \
                 (another repository depends on this crate, say)",
            )
        } else {
            Finding::new(
                &DEAD_CODE,
                format!(
                    "`{}` is not reachable from any binary, test or public API",
                    item.name
                ),
                Location::at(item.file.clone(), item.line),
            )
            .with_fix("remove it, or record why it is kept")
        };
        out.push(finding);
    }
    for mp in m.misplaced.iter().flatten() {
        out.push(
            Finding::new(
                &MISPLACED,
                format!(
                    "used only from {}/ ({} dependents)",
                    mp.suggested_dir, mp.dependents
                ),
                Location::file(mp.file.clone()),
            )
            .with_fix(format!(
                "`bonsai tidy` proposes a reference-safe move into {}/",
                mp.suggested_dir
            )),
        );
    }
    for cycle in m.cycles.iter().flatten() {
        let (head, rest) = cycle.split_first().expect("a cycle has two files");
        out.push(
            Finding::new(
                &STRUCTURE_CYCLE,
                format!(
                    "dependency cycle among {} modules: {}",
                    cycle.len(),
                    cycle.join(" → ")
                ),
                Location::file(head.clone()),
            )
            .with_related(rest.iter().map(Location::file).collect())
            .with_fix("extract the shared piece to a lower layer, or invert one edge"),
        );
    }
}

fn forgotten(m: &Measurement, out: &mut Vec<Finding>) {
    for u in &m.unwired {
        out.push(
            Finding::new(
                &FORGOTTEN_UNWIRED,
                format!(
                    "`{}` is in package `{}` but no module declaration reaches it, so it is not compiled",
                    u.file, u.package
                ),
                Location::file(u.file.clone()),
            )
            .with_fix("declare it in its parent module (`mod name;`, or with `#[path]`), or remove the file"),
        );
    }
    for u in &m.undocumented {
        let what = if u.kind == ItemKind::Module {
            "module"
        } else {
            "item"
        };
        out.push(
            Finding::new(
                &FORGOTTEN_UNDOC,
                format!("public {what} `{}` has no documentation", u.name),
                Location::at(u.file.clone(), u.line),
            )
            .with_fix("add a doc comment"),
        );
    }
}

fn coverage(m: &Measurement, out: &mut Vec<Finding>) {
    for p in m.coverage.unindexed() {
        let location = if p.root.is_empty() { "." } else { &p.root };
        out.push(
            Finding::new(
                &COVERAGE_UNMEASURED,
                format!(
                    "{} package `{}`: no SCIP index covers it, so dead-code and misplaced are not measured",
                    p.lang, p.name
                ),
                Location::file(location),
            )
            .with_fix("index it (`rust-analyzer scip`, `scip-python`, `scip-typescript`) and add the index under .bonsai/indexes/"),
        );
    }
}

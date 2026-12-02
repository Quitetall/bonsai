//! The text summary of `bonsai lean`.

use bonsai_arch_core::{Finding, Severity};
use bonsai_arch_model::near::NearDup;
use bonsai_arch_model::Measurement;

/// How many unindexed packages and top findings the summary lists.
const LISTED: usize = 8;

/// Prints the measurement as a readable summary.
pub fn print(m: &Measurement, near: &[NearDup], findings: &[Finding]) {
    let r = &m.report;
    println!(
        "bonsai lean: {} files, {} composites, depth {}",
        r.files, r.composites, r.max_depth
    );
    println!(
        "  leanness score  : {:.4}  (1.0 = no measured waste)",
        r.score()
    );
    let c = &m.coverage;
    println!(
        "  coverage        : measured {}/{} packages by SCIP",
        c.measured(),
        c.total()
    );
    for p in c.unindexed().take(LISTED) {
        println!("      unindexed: {} {} ({})", p.lang, p.name, root(&p.root));
    }
    if c.total() - c.measured() > LISTED {
        println!("      … and {} more", c.total() - c.measured() - LISTED);
    }
    println!(
        "  duplicate files : {} in {} group(s), {} allowed by [health] allow_duplicates",
        r.dup_files(),
        r.dup_groups.len(),
        r.allowed_dup_files
    );
    println!("  near-duplicates : {} pair(s)", near.len());
    println!(
        "  function clones : {} redundant copies in {} group(s)",
        r.clone_copies,
        m.clones.len()
    );
    println!("  empty dirs      : {}", r.empty_dirs.len());
    println!("  dead code       : {}", counted(r.dead_code));
    println!("  misplaced files : {}", counted(r.misplaced));
    println!(
        "  structure cycles: {}",
        counted(m.cycles.as_ref().map(Vec::len))
    );
    println!(
        "  forgotten       : {} unwired file(s), {} undocumented public item(s)",
        m.unwired.len(),
        m.undocumented.len()
    );
    let mut top: Vec<&Finding> = findings
        .iter()
        .filter(|f| f.severity != Severity::Info)
        .collect();
    top.truncate(LISTED);
    if !top.is_empty() {
        println!("  top findings:");
        for f in top {
            let at = match f.location.line {
                Some(l) => format!("{}:{l}", f.location.file),
                None => f.location.file.clone(),
            };
            println!("    [{}] {at}: {}", f.rule.id, f.message);
        }
    }
}

fn counted(n: Option<usize>) -> String {
    n.map_or_else(
        || "not measured (no SCIP coverage)".to_string(),
        |n| n.to_string(),
    )
}

fn root(root: &str) -> &str {
    if root.is_empty() {
        "."
    } else {
        root
    }
}

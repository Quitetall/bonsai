//! The leanness measurement: how much of a repository is duplication or empty structure.
//!
//! Counts are exact; [`LeanReport::score`] is a relative blend in `[0, 1]`. Dead code and
//! misplacement need a SCIP index and are `None` until a caller measures them: never
//! reported as zero.

use crate::scan::Scan;
use crate::tree::{Kind, Tree};
use std::collections::BTreeMap;

/// A set of files with byte-identical contents inside one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DupGroup {
    /// The files, sorted.
    pub files: Vec<String>,
    /// Lines in each copy.
    pub loc: usize,
}

/// One measurement of a repository.
#[derive(Debug, Clone, Default)]
pub struct LeanReport {
    /// Atom nodes (files).
    pub files: usize,
    /// Composite nodes, root included.
    pub composites: usize,
    /// Non-root composites with no file anywhere beneath them, sorted.
    pub empty_dirs: Vec<String>,
    /// Identical-content groups within one nested repository, largest first.
    pub dup_groups: Vec<DupGroup>,
    /// Contents that appear in more than one nested repository. Not waste: separate
    /// repositories legitimately carry copies (a per-submodule LICENSE).
    pub cross_repo_mirrors: usize,
    /// The deepest containment path, counting the root as 1.
    pub max_depth: usize,
    /// Redundant copies in `[health] allow_duplicates` files: reported as allowed, never as
    /// waste.
    pub allowed_dup_files: usize,
    /// Redundant function copies: every copy beyond the first of each clone group (3 copies
    /// of one body count 2).
    pub clone_copies: usize,
    /// Dead symbols; `None` when not measured.
    pub dead_code: Option<usize>,
    /// Misplaced files; `None` when not measured.
    pub misplaced: Option<usize>,
}

impl LeanReport {
    /// Redundant files: every copy beyond the first of each group.
    pub fn dup_files(&self) -> usize {
        self.dup_groups
            .iter()
            .map(|g| g.files.len().saturating_sub(1))
            .sum()
    }

    /// `1 - (0.7 * duplicate ratio + 0.3 * empty-directory ratio)`, clamped to `[0, 1]`.
    pub fn score(&self) -> f64 {
        let dup_ratio = ratio(self.dup_files(), self.files);
        let empty_ratio = ratio(self.empty_dirs.len(), self.composites);
        (1.0 - (0.7 * dup_ratio + 0.3 * empty_ratio)).clamp(0.0, 1.0)
    }
}

fn ratio(num: usize, den: usize) -> f64 {
    if den == 0 {
        0.0
    } else {
        num as f64 / den as f64
    }
}

/// Measures `tree` (structure: counts, empty directories, depth) and `scan` (content:
/// duplicates and mirrors). Files matching a glob of `allow_duplicates` are left out of the
/// duplicate groups and counted in [`LeanReport::allowed_dup_files`].
pub fn analyze(tree: &Tree, scan: &Scan, allow_duplicates: &[String]) -> LeanReport {
    let mut report = LeanReport::default();
    let counts = tree.fold(&|node, kids: &[usize]| match node.kind {
        Kind::Atom => 1usize,
        Kind::Composite => kids.iter().sum(),
    });
    for node in tree.nodes.values() {
        match node.kind {
            Kind::Atom => report.files += 1,
            Kind::Composite => {
                report.composites += 1;
                if node.id != tree.root && counts.get(&node.id).copied().unwrap_or(0) == 0 {
                    report.empty_dirs.push(node.id.clone());
                }
            }
        }
    }
    report.empty_dirs.sort();
    let depths = tree.fold(&|node, kids: &[usize]| {
        1 + kids.iter().copied().max().unwrap_or(0) * (node.kind == Kind::Composite) as usize
    });
    report.max_depth = depths.get(&tree.root).copied().unwrap_or(0);
    (report.dup_groups, report.cross_repo_mirrors) = exact_dups(scan);
    report.allowed_dup_files = apply_allow(&mut report.dup_groups, allow_duplicates);
    report
}

/// True when `file` matches one of `globs`.
pub fn is_allowed(globs: &[String], file: &str) -> bool {
    globs
        .iter()
        .any(|g| bonsai_arch_config::glob_match(g, file))
}

/// Removes allowed files from `groups` (a group left with one file disappears) and returns
/// the redundant copies that removal accounts for.
fn apply_allow(groups: &mut Vec<DupGroup>, globs: &[String]) -> usize {
    if globs.is_empty() {
        return 0;
    }
    let before: usize = groups.iter().map(|g| g.files.len() - 1).sum();
    for g in groups.iter_mut() {
        g.files.retain(|f| !is_allowed(globs, f));
    }
    groups.retain(|g| g.files.len() > 1);
    let after: usize = groups.iter().map(|g| g.files.len() - 1).sum();
    before - after
}

/// Identical-content groups, split by nested repository, and the number of contents shared
/// between repositories. Equal blake3 hashes are taken as equal contents.
fn exact_dups(scan: &Scan) -> (Vec<DupGroup>, usize) {
    let mut by_hash: BTreeMap<[u8; 32], Vec<(&str, usize, &str)>> = BTreeMap::new();
    for f in &scan.files {
        let Some(h) = f.hash else { continue };
        by_hash
            .entry(h)
            .or_default()
            .push((&f.rel, f.lines as usize, &f.sub_repo));
    }
    let mut groups = Vec::new();
    let mut mirrors = 0usize;
    for (_, group) in by_hash {
        let mut by_sub: BTreeMap<&str, Vec<(&str, usize)>> = BTreeMap::new();
        for (rel, loc, sub) in group {
            by_sub.entry(sub).or_default().push((rel, loc));
        }
        if by_sub.len() > 1 {
            mirrors += 1;
        }
        for (_, mut g) in by_sub {
            if g.len() > 1 {
                g.sort();
                let loc = g[0].1;
                groups.push(DupGroup {
                    files: g.into_iter().map(|(rel, _)| rel.to_string()).collect(),
                    loc,
                });
            }
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.files.len()));
    (groups, mirrors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::FileFacts;
    use bonsai_arch_config::Config;

    fn fact(rel: &str, sub: &str, byte: u8) -> FileFacts {
        FileFacts {
            rel: rel.into(),
            sub_repo: sub.into(),
            size: 1,
            hash: Some([byte; 32]),
            lines: 3,
        }
    }

    #[test]
    fn duplicates_count_within_a_repo_and_mirror_across_repos() {
        let scan = Scan {
            files: vec![
                fact("a", "", 1),
                fact("b", "", 1),
                fact("c", "", 1),
                fact("s/l", "s", 2),
                fact("l", "", 2),
            ],
            sub_repos: vec!["s".into()],
        };
        let names: Vec<String> = scan.files.iter().map(|f| f.rel.clone()).collect();
        let tree = Tree::build(&Config::default(), &names);
        let r = analyze(&tree, &scan, &[]);
        assert_eq!(r.dup_files(), 2);
        assert_eq!(r.cross_repo_mirrors, 1);
        assert_eq!(r.files, 5);
        assert!((r.score() - (1.0 - 0.7 * 2.0 / 5.0)).abs() < 1e-12);
    }

    #[test]
    fn allowed_duplicates_are_dropped_and_counted() {
        let scan = Scan {
            files: vec![
                fact("a/LICENSE", "", 1),
                fact("b/LICENSE", "", 1),
                fact("c/LICENSE", "", 1),
                fact("x.txt", "", 2),
                fact("y.txt", "", 2),
            ],
            sub_repos: Vec::new(),
        };
        let names: Vec<String> = scan.files.iter().map(|f| f.rel.clone()).collect();
        let tree = Tree::build(&Config::default(), &names);
        let r = analyze(&tree, &scan, &["**/LICENSE".to_string()]);
        assert_eq!(r.dup_files(), 1, "only x.txt ≡ y.txt remains");
        assert_eq!(r.allowed_dup_files, 2);
    }

    #[test]
    fn a_declared_directory_with_no_files_is_empty() {
        let cfg = Config::parse("[[node]]\nid = \"gone\"\n").unwrap();
        let tree = Tree::build(&cfg, &["a.rs".to_string()]);
        let r = analyze(&tree, &Scan::default(), &[]);
        assert_eq!(r.empty_dirs, ["gone"]);
        assert_eq!(r.composites, 2);
        assert_eq!(r.max_depth, 2);
        assert!((r.score() - 0.85).abs() < 1e-12);
    }
}

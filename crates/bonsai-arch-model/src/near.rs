//! Near-duplicate files: text files that share most of their lines but are not identical.
//!
//! Each file is reduced to the set of its normalized, non-trivial lines; two files are near
//! duplicates when the Jaccard similarity of those sets reaches the threshold. A shared-line
//! inverted index keeps the search near-linear, and lines found in many files (boilerplate)
//! are ignored.

use crate::scan::{parallel_map, Scan};
use std::collections::BTreeMap;
use std::path::Path;

/// Similarity from which a pair is reported.
pub const THRESHOLD: f64 = 0.85;

/// Two similar files.
#[derive(Debug, Clone, PartialEq)]
pub struct NearDup {
    /// The first file (sorted before `b`).
    pub a: String,
    /// The second file.
    pub b: String,
    /// Jaccard similarity of their line sets, below 1.0.
    pub similarity: f64,
}

/// Files with fewer distinct lines than this carry too little signal.
const MIN_LINES: usize = 8;
/// A line present in more files than this is boilerplate.
const MAX_DOC_FREQ: usize = 40;
/// Candidate pairs must share this many lines.
const MIN_SHARED: usize = 5;

/// Near-duplicate pairs among the hashed files of `scan`, most similar first. A pair split
/// across nested repositories is a legitimate copy and is left out, as is any pair with a file
/// for which `allowed` is true.
pub fn near_duplicates(root: &Path, scan: &Scan, allowed: &dyn Fn(&str) -> bool) -> Vec<NearDup> {
    let candidates: Vec<&crate::scan::FileFacts> = scan
        .files
        .iter()
        .filter(|f| f.hash.is_some() && !allowed(&f.rel))
        .collect();
    let rels: Vec<String> = candidates.iter().map(|f| f.rel.clone()).collect();
    let shingled = parallel_map(&rels, |rel| {
        let bytes = std::fs::read(root.join(rel)).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        let set = shingles(&text);
        (set.len() >= MIN_LINES).then_some(set)
    });
    let mut paths = Vec::new();
    let mut sets = Vec::new();
    let mut subs = Vec::new();
    for (facts, set) in candidates.iter().zip(shingled) {
        if let Some(set) = set {
            paths.push(facts.rel.as_str());
            subs.push(facts.sub_repo.as_str());
            sets.push(set);
        }
    }
    let mut inverted: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (i, set) in sets.iter().enumerate() {
        for &h in set {
            inverted.entry(h).or_default().push(i);
        }
    }
    let mut shared: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for files in inverted.values().filter(|f| f.len() <= MAX_DOC_FREQ) {
        for (n, &a) in files.iter().enumerate() {
            for &b in &files[n + 1..] {
                *shared.entry((a, b)).or_default() += 1;
            }
        }
    }
    let mut out = Vec::new();
    for ((i, j), n) in shared {
        if n < MIN_SHARED || subs[i] != subs[j] {
            continue;
        }
        let similarity = jaccard(&sets[i], &sets[j]);
        if (THRESHOLD..1.0).contains(&similarity) {
            let (a, b) = if paths[i] <= paths[j] { (i, j) } else { (j, i) };
            out.push(NearDup {
                a: paths[a].to_string(),
                b: paths[b].to_string(),
                similarity,
            });
        }
    }
    out.sort_by(|x, y| {
        y.similarity
            .total_cmp(&x.similarity)
            .then_with(|| x.a.cmp(&y.a))
    });
    out
}

/// The sorted, de-duplicated hashes of the non-trivial trimmed lines of `text`.
fn shingles(text: &str) -> Vec<u64> {
    let mut set: Vec<u64> = text
        .lines()
        .map(str::trim)
        .filter(|t| t.len() >= 4 && !matches!(*t, "}" | "{" | ")"))
        .map(|t| fnv1a(t.as_bytes()))
        .collect();
    set.sort_unstable();
    set.dedup();
    set
}

/// FNV-1a, 64 bits: stable across runs and machines.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

/// Jaccard similarity of two sorted, de-duplicated slices.
fn jaccard(a: &[u64], b: &[u64]) -> f64 {
    let (mut i, mut j, mut both) = (0, 0, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                both += 1;
                i += 1;
                j += 1;
            }
        }
    }
    both as f64 / (a.len() + b.len() - both).max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similar_files_pair_and_allowed_ones_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let body: String = (0..20)
            .map(|i| format!("let v{i} = compute({i});\n"))
            .collect();
        std::fs::write(dir.path().join("x.rs"), format!("{body}return v0;\n")).unwrap();
        std::fs::write(dir.path().join("y.rs"), format!("{body}return v19;\n")).unwrap();
        let names = vec!["x.rs".to_string(), "y.rs".to_string()];
        let scan = Scan::run(dir.path(), &names);
        let pairs = near_duplicates(dir.path(), &scan, &|_| false);
        assert_eq!(pairs.len(), 1, "{pairs:?}");
        assert_eq!((pairs[0].a.as_str(), pairs[0].b.as_str()), ("x.rs", "y.rs"));
        assert!(near_duplicates(dir.path(), &scan, &|f| f == "y.rs").is_empty());
    }
}

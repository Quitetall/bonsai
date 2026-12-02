//! `bonsai stat`: subtree rollups ranked by a relative complexity score.

use super::treeview::{file_counts, Facets};
use bonsai_arch_model::{Kind, NodeId, RepoModel, Tree};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Files larger than this are not read for line counts.
const LOC_CAP_BYTES: u64 = 2_000_000;

/// Arguments of `bonsai stat`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Show the top-N most complex subtrees.
    #[arg(long, default_value = "15")]
    top: usize,
}

/// Runs `bonsai stat`: a bottom-up fold of line counts, damped by branching breadth.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let model = RepoModel::load(&args.root)?;
    let tree = model.capability_tree();
    let counts = file_counts(&tree);
    let loc = atom_loc(&tree, &Facets::new(&model), &args.root);
    let scores = tree.fold(&|node, kids: &[f64]| match node.kind {
        Kind::Atom => loc.get(&node.id).copied().unwrap_or(0) as f64,
        // A wide composite is more to hold in your head than a deep, narrow one.
        Kind::Composite => {
            let breadth = (node.children.len() as f64).max(1.0);
            kids.iter().sum::<f64>() * (1.0 + breadth.ln() / 10.0)
        }
    });
    let total = scores.get(&tree.root).copied().unwrap_or(0.0).max(1.0);
    let mut ranked: Vec<(&NodeId, f64)> = scores
        .iter()
        .filter(|(id, _)| **id != tree.root && tree.nodes[*id].kind == Kind::Composite)
        .map(|(id, s)| (id, *s))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    println!(
        "bonsai stat — {} nodes, {} files\n",
        tree.nodes.len(),
        counts[&tree.root]
    );
    println!("  {:>6}  {:>6}  {:>5}   subtree", "cplx%", "files", "loc");
    for (id, score) in ranked.into_iter().take(args.top) {
        let subtree_loc: usize = descendant_atoms(&tree, id)
            .iter()
            .map(|a| loc.get(a).copied().unwrap_or(0))
            .sum();
        println!(
            "  {:>5.1}%  {:>6}  {subtree_loc:>5}   {id}",
            100.0 * score / total,
            counts.get(id).copied().unwrap_or(0)
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// The line count of each atom's first anchor (a file atom anchors itself), read from disk.
fn atom_loc(tree: &Tree, facets: &Facets<'_>, root: &Path) -> BTreeMap<NodeId, usize> {
    let mut out = BTreeMap::new();
    for node in tree.nodes.values().filter(|n| n.kind == Kind::Atom) {
        let anchor = match facets.spec(&node.id) {
            Some(spec) => spec.anchors.first().map(String::as_str),
            None => Some(node.id.as_str()),
        };
        let Some(anchor) = anchor else { continue };
        let path = root.join(anchor);
        let small = std::fs::metadata(&path).is_ok_and(|m| m.len() <= LOC_CAP_BYTES);
        if let Some(text) = small.then(|| std::fs::read_to_string(&path).ok()).flatten() {
            out.insert(node.id.clone(), text.lines().count());
        }
    }
    out
}

/// Every atom id under `id`.
fn descendant_atoms(tree: &Tree, id: &NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![id.clone()];
    while let Some(cur) = stack.pop() {
        if let Some(n) = tree.nodes.get(&cur) {
            if n.kind == Kind::Atom {
                out.push(cur);
            } else {
                stack.extend(n.children.iter().cloned());
            }
        }
    }
    out
}

//! `bonsai tree`: the annotated capability tree.

use super::treeview::{file_counts, leaf_name, Facets};
use bonsai_arch_model::{Kind, NodeId, RepoModel, Tree};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai tree`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Expand file atoms (default: composites with a subtree file count).
    #[arg(long)]
    files: bool,
    /// Max depth to render (deeper nodes collapse into their count).
    #[arg(long)]
    depth: Option<usize>,
}

struct Render<'a> {
    tree: &'a Tree,
    facets: Facets<'a>,
    counts: BTreeMap<NodeId, usize>,
    files: bool,
    max_depth: Option<usize>,
}

/// Runs `bonsai tree`.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let model = RepoModel::load(&args.root)?;
    let tree = model.capability_tree();
    let render = Render {
        counts: file_counts(&tree),
        facets: Facets::new(&model),
        tree: &tree,
        files: args.files,
        max_depth: args.depth,
    };
    println!(
        "▸ {}  ({} files)",
        leaf_name(&tree.root),
        render.counts.get(&tree.root).copied().unwrap_or(0)
    );
    render.children(&tree.root, "", 1);
    Ok(ExitCode::SUCCESS)
}

impl Render<'_> {
    /// Prints a node's children with box-drawing connectors.
    fn children(&self, id: &NodeId, prefix: &str, depth: usize) {
        let Some(node) = self.tree.nodes.get(id) else {
            return;
        };
        let kids: Vec<&NodeId> = node
            .children
            .iter()
            .filter(|c| self.files || self.tree.nodes.get(*c).is_none_or(|n| n.kind != Kind::Atom))
            .collect();
        for (i, cid) in kids.iter().enumerate() {
            let (branch, cont) = if i + 1 == kids.len() {
                ("└─ ", "   ")
            } else {
                ("├─ ", "│  ")
            };
            let child = &self.tree.nodes[*cid];
            let name = leaf_name(cid);
            let facet = self.facets.tag(cid, child.kind);
            match child.kind {
                Kind::Composite => {
                    let count = self.counts.get(*cid).copied().unwrap_or(0);
                    let collapsed = self.max_depth.is_some_and(|m| depth >= m);
                    let hint = if collapsed && count > 0 { " …" } else { "" };
                    println!("{prefix}{branch}▸ {name}  ({count} files){facet}{hint}");
                    if !collapsed {
                        self.children(cid, &format!("{prefix}{cont}"), depth + 1);
                    }
                }
                Kind::Atom => println!("{prefix}{branch}{name}{facet}"),
            }
        }
    }
}

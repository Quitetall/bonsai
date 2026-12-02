//! Builds the capability [`Tree`] from `bonsai.toml` and a file list.

use crate::tree::{Kind, Node, NodeId, Tree};
use bonsai_arch_config::Config;
use std::collections::{BTreeMap, BTreeSet};

impl Tree {
    /// The tree of `config`'s declared nodes with every file of `files` (repository-relative,
    /// `/`-separated) added as an atom beneath its nearest declared directory node, or the
    /// root. A declared node with a file's id keeps its place. A node with no `parent`
    /// belongs to the root.
    pub fn build(config: &Config, files: &[String]) -> Tree {
        build(config, files, false)
    }

    /// Like [`build`](Self::build), but with one composite node per directory that holds a
    /// file, as Bonsai derives them when a repository has no `bonsai.toml`.
    pub fn build_derived(config: &Config, files: &[String]) -> Tree {
        build(config, files, true)
    }
}

fn build(config: &Config, files: &[String], derive_dirs: bool) -> Tree {
    let root_id = if config.bonsai.root.is_empty() {
        ".".to_string()
    } else {
        config.bonsai.root.clone()
    };
    let mut nodes: BTreeMap<NodeId, Node> = BTreeMap::new();
    nodes.insert(root_id.clone(), Node::new(root_id.clone(), Kind::Composite));

    if derive_dirs {
        for dir in directories(files) {
            let parent = dir
                .rsplit_once('/')
                .map_or_else(|| root_id.clone(), |(head, _)| head.to_string());
            let mut n = Node::new(dir.clone(), Kind::Composite);
            n.parent = Some(parent);
            nodes.insert(dir, n);
        }
    }
    for spec in &config.nodes {
        let kind = match spec.kind.as_deref() {
            Some("atom") => Kind::Atom,
            _ => Kind::Composite,
        };
        let mut n = Node::new(spec.id.clone(), kind);
        n.parent = Some(spec.parent.clone().unwrap_or_else(|| root_id.clone()));
        n.depends_on = spec.depends_on.clone();
        nodes.insert(spec.id.clone(), n);
    }

    for file in files {
        if nodes.contains_key(file) {
            continue; // a declared node already placed this file
        }
        let home = file
            .rsplit_once('/')
            .map_or_else(|| root_id.clone(), |(dir, _)| nearest_node(&nodes, dir));
        let mut n = Node::new(file.clone(), Kind::Atom);
        n.parent = Some(home);
        nodes.insert(file.clone(), n);
    }

    wire_children(&mut nodes);
    let mut tree = Tree::new(root_id);
    tree.nodes = nodes;
    tree
}

/// Every directory that is an ancestor of some file, as a path.
fn directories(files: &[String]) -> BTreeSet<String> {
    let mut dirs = BTreeSet::new();
    for file in files {
        let mut cur = file.as_str();
        while let Some((head, _)) = cur.rsplit_once('/') {
            if !dirs.insert(head.to_string()) {
                break; // its ancestors were added with it
            }
            cur = head;
        }
    }
    dirs
}

/// Walks `id` up its `/` ancestors to the first existing node. Falls back to the literal
/// id `"."`, as Bonsai 0.1 does, even when the configured root has another name.
fn nearest_node(nodes: &BTreeMap<NodeId, Node>, id: &str) -> NodeId {
    let mut cur = id;
    loop {
        if nodes.contains_key(cur) {
            return cur.to_string();
        }
        match cur.rsplit_once('/') {
            Some((head, _)) => cur = head,
            None => return ".".to_string(),
        }
    }
}

/// Lists every node in its parent's `children`, so one-home holds both ways.
fn wire_children(nodes: &mut BTreeMap<NodeId, Node>) {
    let links: Vec<(NodeId, NodeId)> = nodes
        .values()
        .filter_map(|n| n.parent.clone().map(|p| (p, n.id.clone())))
        .collect();
    for (parent, child) in links {
        if let Some(p) = nodes.get_mut(&parent) {
            if !p.children.contains(&child) {
                p.children.push(child);
            }
        }
    }
    for n in nodes.values_mut() {
        n.children.sort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(toml: &str) -> Config {
        Config::parse(toml).unwrap()
    }

    fn files(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn files_hang_under_the_nearest_declared_directory() {
        let cfg = config("[[node]]\nid = \"src\"\n");
        let tree = Tree::build(&cfg, &files(&["README.md", "src/a/b.rs", "docs/x.md"]));
        assert_eq!(tree.nodes["src/a/b.rs"].parent.as_deref(), Some("src"));
        assert_eq!(tree.nodes["README.md"].parent.as_deref(), Some("."));
        assert_eq!(tree.nodes["docs/x.md"].parent.as_deref(), Some("."));
        assert!(tree.check().is_empty());
    }

    #[test]
    fn derived_directories_nest() {
        let tree = Tree::build_derived(&Config::default(), &files(&["a/b/c.rs", "a/d.rs"]));
        assert_eq!(tree.nodes["a/b"].parent.as_deref(), Some("a"));
        assert_eq!(tree.nodes["a/b/c.rs"].parent.as_deref(), Some("a/b"));
        assert!(tree.check().is_empty());
    }

    #[test]
    fn an_authored_parent_that_does_not_exist_is_reported() {
        let cfg = config("[[node]]\nid = \"a\"\nparent = \"ghost\"\n");
        let errs = Tree::build(&cfg, &[]).check();
        assert_eq!(
            errs,
            [
                "a: parent 'ghost' missing".to_string(),
                "a: not reachable from root '.'".to_string()
            ]
        );
    }
}

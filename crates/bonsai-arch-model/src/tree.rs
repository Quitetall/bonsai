//! The capability tree: the declared `[[node]]`s, plus every repository file as an atom
//! beneath its nearest declared directory, and the fail-closed invariants over it.
//!
//! A node's `parent` is its authored home, which may differ from where a file physically
//! sits. The tree is built from a file list, never from the disk, so the same code judges
//! whatever list the caller hands it.

use std::collections::{BTreeMap, HashSet};

/// Hierarchical id of a node: a declared id, or a repository-relative path.
pub type NodeId = String;

/// Whether a node is a leaf or may contain other nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An irreducible leaf: a file.
    Atom,
    /// A node that may contain child nodes.
    Composite,
}

/// One node of the capability tree.
#[derive(Debug, Clone)]
pub struct Node {
    /// The node's id.
    pub id: NodeId,
    /// Leaf or composite.
    pub kind: Kind,
    /// The one containment parent; `None` only for the root.
    pub parent: Option<NodeId>,
    /// Child nodes, sorted.
    pub children: Vec<NodeId>,
    /// Ids this node uses (the dependency graph, which must stay acyclic).
    pub depends_on: Vec<NodeId>,
}

impl Node {
    /// A node with no parent, children or dependencies.
    pub fn new(id: impl Into<NodeId>, kind: Kind) -> Self {
        Node {
            id: id.into(),
            kind,
            parent: None,
            children: Vec::new(),
            depends_on: Vec::new(),
        }
    }
}

/// A set of nodes rooted at one node.
#[derive(Debug, Clone)]
pub struct Tree {
    /// Every node by id.
    pub nodes: BTreeMap<NodeId, Node>,
    /// The id of the root node.
    pub root: NodeId,
}

impl Tree {
    /// An empty tree whose root is `root`.
    pub fn new(root: impl Into<NodeId>) -> Self {
        Tree {
            nodes: BTreeMap::new(),
            root: root.into(),
        }
    }

    /// Adds `node`, replacing any node with the same id.
    pub fn insert(&mut self, node: Node) {
        self.nodes.insert(node.id.clone(), node);
    }

    /// The fail-closed invariants. Returns every violation (empty means valid): exactly
    /// one parentless root; every `parent`, `child` and `depends_on` id resolves; one home
    /// per node (parent and child agree), every node reachable from the root without a
    /// cycle; the dependency graph is acyclic.
    pub fn check(&self) -> Vec<String> {
        let mut errs = Vec::new();

        match self.nodes.get(&self.root) {
            None => errs.push(format!("root '{}' is not a node", self.root)),
            Some(r) if r.parent.is_some() => {
                errs.push(format!("root '{}' must have no parent", self.root))
            }
            _ => {}
        }

        for n in self.nodes.values() {
            match &n.parent {
                Some(p) => match self.nodes.get(p) {
                    None => errs.push(format!("{}: parent '{}' missing", n.id, p)),
                    Some(par) if !par.children.contains(&n.id) => errs.push(format!(
                        "{}: parent '{}' does not list it as a child (one-home broken)",
                        n.id, p
                    )),
                    _ => {}
                },
                None if n.id != self.root => errs.push(format!(
                    "{}: no parent (only the root may be parentless)",
                    n.id
                )),
                None => {}
            }
            for c in &n.children {
                match self.nodes.get(c) {
                    None => errs.push(format!("{}: child '{}' missing", n.id, c)),
                    Some(ch) if ch.parent.as_ref() != Some(&n.id) => errs.push(format!(
                        "{}: child '{}' does not name it as parent (one-home broken)",
                        n.id, c
                    )),
                    _ => {}
                }
            }
            for d in &n.depends_on {
                if !self.nodes.contains_key(d) {
                    errs.push(format!("{}: depends_on '{}' missing", n.id, d));
                }
            }
        }

        for n in self.nodes.values() {
            if n.id == self.root {
                continue;
            }
            let mut seen = HashSet::new();
            let mut cur = Some(n.id.clone());
            let mut ok = false;
            while let Some(id) = cur {
                if id == self.root {
                    ok = true;
                    break;
                }
                if !seen.insert(id.clone()) {
                    errs.push(format!("{}: containment cycle", n.id));
                    ok = true; // reported; do not also report it unreachable
                    break;
                }
                cur = self.nodes.get(&id).and_then(|x| x.parent.clone());
            }
            if !ok {
                errs.push(format!("{}: not reachable from root '{}'", n.id, self.root));
            }
        }

        if let Some(cycle) = self.dep_cycle() {
            errs.push(format!("dependency cycle: {}", cycle.join(" -> ")));
        }
        errs
    }

    /// The first cycle in the `depends_on` graph (depth-first, three colours), as a path
    /// that ends where it began.
    fn dep_cycle(&self) -> Option<Vec<NodeId>> {
        // 0 = unseen, 1 = on the stack, 2 = done
        fn visit(
            id: &NodeId,
            nodes: &BTreeMap<NodeId, Node>,
            colour: &mut BTreeMap<NodeId, u8>,
            path: &mut Vec<NodeId>,
        ) -> Option<Vec<NodeId>> {
            colour.insert(id.clone(), 1);
            path.push(id.clone());
            if let Some(n) = nodes.get(id) {
                for d in &n.depends_on {
                    match colour.get(d).copied().unwrap_or(0) {
                        1 => {
                            let mut c = path.clone();
                            c.push(d.clone());
                            return Some(c);
                        }
                        0 => {
                            if let Some(c) = visit(d, nodes, colour, path) {
                                return Some(c);
                            }
                        }
                        _ => {}
                    }
                }
            }
            path.pop();
            colour.insert(id.clone(), 2);
            None
        }

        let mut colour: BTreeMap<NodeId, u8> = BTreeMap::new();
        for id in self.nodes.keys() {
            if colour.get(id).copied().unwrap_or(0) == 0 {
                let mut path = Vec::new();
                if let Some(c) = visit(id, &self.nodes, &mut colour, &mut path) {
                    return Some(c);
                }
            }
        }
        None
    }

    /// Folds the containment tree bottom-up: `f(node, folded_children)` at every node
    /// reachable from the root. Returns the value at each node. A node met again while it
    /// is still being folded (a containment cycle, which [`check`](Self::check) reports) is
    /// left out instead of recursing forever.
    pub fn fold<T, F>(&self, f: &F) -> BTreeMap<NodeId, T>
    where
        T: Clone,
        F: Fn(&Node, &[T]) -> T,
    {
        let mut out = BTreeMap::new();
        let mut open = HashSet::new();
        self.fold_rec(&self.root, f, &mut out, &mut open);
        out
    }

    fn fold_rec<T, F>(
        &self,
        id: &NodeId,
        f: &F,
        out: &mut BTreeMap<NodeId, T>,
        open: &mut HashSet<NodeId>,
    ) -> Option<T>
    where
        T: Clone,
        F: Fn(&Node, &[T]) -> T,
    {
        let n = self.nodes.get(id)?;
        if !open.insert(id.clone()) {
            return None;
        }
        let mut kids = Vec::with_capacity(n.children.len());
        for c in &n.children {
            if let Some(v) = self.fold_rec(c, f, out, open) {
                kids.push(v);
            }
        }
        open.remove(id);
        let v = f(n, &kids);
        out.insert(id.clone(), v.clone());
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: &str, kind: Kind, parent: Option<&str>, children: &[&str]) -> Node {
        let mut node = Node::new(id, kind);
        node.parent = parent.map(str::to_string);
        node.children = children.iter().map(|s| s.to_string()).collect();
        node
    }

    fn sample() -> Tree {
        let mut t = Tree::new("root");
        t.insert(n("root", Kind::Composite, None, &["a", "b"]));
        t.insert(n("a", Kind::Composite, Some("root"), &["a.1"]));
        t.insert(n("a.1", Kind::Atom, Some("a"), &[]));
        t.insert(n("b", Kind::Atom, Some("root"), &[]));
        t
    }

    #[test]
    fn valid_tree_passes() {
        assert!(sample().check().is_empty());
    }

    #[test]
    fn fold_counts_leaves_at_every_depth() {
        let counts = sample().fold(&|node: &Node, kids: &[usize]| match node.kind {
            Kind::Atom => 1usize,
            Kind::Composite => kids.iter().sum(),
        });
        assert_eq!((counts["root"], counts["a"], counts["b"]), (2, 1, 1));
    }

    #[test]
    fn one_home_violation_is_detected() {
        let mut t = Tree::new("root");
        t.insert(n("root", Kind::Composite, None, &["a"]));
        t.insert(n("a", Kind::Atom, Some("root"), &[]));
        t.insert(n("b", Kind::Atom, Some("root"), &[]));
        assert!(t.check().iter().any(|e| e.contains("one-home")));
    }

    #[test]
    fn dependency_cycle_is_detected() {
        let mut t = Tree::new("root");
        t.insert(n("root", Kind::Composite, None, &["a", "b"]));
        let mut a = n("a", Kind::Atom, Some("root"), &[]);
        let mut b = n("b", Kind::Atom, Some("root"), &[]);
        a.depends_on = vec!["b".into()];
        b.depends_on = vec!["a".into()];
        t.insert(a);
        t.insert(b);
        assert_eq!(t.check(), ["dependency cycle: a -> b -> a".to_string()]);
    }

    #[test]
    fn fold_survives_a_containment_cycle() {
        let mut t = Tree::new("root");
        t.insert(n("root", Kind::Composite, Some("a"), &["a"]));
        t.insert(n("a", Kind::Composite, Some("root"), &["root"]));
        let counts = t.fold(&|_: &Node, kids: &[usize]| 1 + kids.iter().sum::<usize>());
        assert!(counts.contains_key("root"));
        assert!(!t.check().is_empty());
    }
}

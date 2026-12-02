//! The Rust rewriter: which paths name the moved module and how they are respelled. It
//! reads `use` trees, expression and type paths from tree-sitter-rust, resolves each against
//! the module it sits in (`crate::`, `self::`, `super::` and bare child names), and rewrites
//! only those that reach the old module path. Macro bodies are token trees and are not read:
//! a path hidden there is left alone and the verify step is what catches it.

use super::TextEdit;
use std::collections::BTreeSet;
use tree_sitter::{Node, Parser};

/// How a file spells the root of the moved module's crate.
#[derive(Debug, Clone)]
pub(crate) enum CrateHead {
    /// `crate::…`: the file is in the same crate.
    Crate,
    /// `name::…`: the file is another target of the package, reaching the library by name.
    Named(String),
}

/// The move, as the rewriter sees it.
pub(crate) struct Rename<'a> {
    pub old: &'a [String],
    pub new: &'a [String],
    /// Every module path of the crate (inline ones included), for resolving bare names.
    pub modules: &'a BTreeSet<Vec<String>>,
}

/// One scan of one file.
pub(crate) struct Scan<'a> {
    pub rename: &'a Rename<'a>,
    pub head: &'a CrateHead,
    /// Module path of the file within its crate.
    pub file_module: &'a [String],
    /// The file is the one being moved.
    pub moved: bool,
}

#[derive(Clone)]
struct Seg {
    text: String,
    start: usize,
    end: usize,
}

struct Leaf {
    segs: Vec<Seg>,
    alias: Option<String>,
    glob: bool,
}

enum Action {
    Keep,
    Respell(usize),
    Absolute(usize, String),
}

enum Kind {
    Crate,
    Slf,
    Super(usize),
    Bare,
}

/// Every edit that respells a path to the moved module in `text`.
pub(crate) fn rewrite(text: &str, scan: &Scan<'_>) -> Vec<TextEdit> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("tree-sitter-rust matches the tree-sitter version");
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let ctx = Ctx {
        text,
        scan,
        out: &mut out,
    };
    let mut ctx = ctx;
    ctx.visit(tree.root_node(), &scan.file_module.to_vec(), 0);
    out
}

struct Ctx<'a, 'o> {
    text: &'a str,
    scan: &'a Scan<'a>,
    out: &'o mut Vec<TextEdit>,
}

impl Ctx<'_, '_> {
    fn src(&self, n: Node<'_>) -> &str {
        &self.text[n.start_byte()..n.end_byte()]
    }

    fn visit(&mut self, node: Node<'_>, module: &Vec<String>, depth: usize) {
        match node.kind() {
            "use_declaration" => self.use_decl(node, module, depth),
            "mod_item" => {
                let Some(body) = node.child_by_field_name("body") else {
                    return;
                };
                let mut inner = module.clone();
                if let Some(name) = node.child_by_field_name("name") {
                    inner.push(self.src(name).to_string());
                }
                self.visit_children(body, &inner, depth + 1);
            }
            "macro_invocation" => {
                if let Some(m) = node.child_by_field_name("macro") {
                    self.visit(m, module, depth);
                }
            }
            "attribute_item" | "inner_attribute_item" => {}
            "scoped_identifier" | "scoped_type_identifier" => {
                if !self.path(node, module, depth) {
                    self.visit_children(node, module, depth);
                }
            }
            _ => self.visit_children(node, module, depth),
        }
    }

    fn visit_children(&mut self, node: Node<'_>, module: &Vec<String>, depth: usize) {
        let mut cursor = node.walk();
        let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
        for child in children {
            self.visit(child, module, depth);
        }
    }

    fn flatten(&self, node: Node<'_>) -> Option<Vec<Seg>> {
        match node.kind() {
            "identifier" | "type_identifier" | "crate" | "self" | "super" => Some(vec![Seg {
                text: self.src(node).to_string(),
                start: node.start_byte(),
                end: node.end_byte(),
            }]),
            "scoped_identifier" | "scoped_type_identifier" => {
                let mut segs = self.flatten(node.child_by_field_name("path")?)?;
                segs.extend(self.flatten(node.child_by_field_name("name")?)?);
                Some(segs)
            }
            _ => None,
        }
    }

    fn classify(&self, segs: &[Seg]) -> Option<(Kind, usize)> {
        let first = segs[0].text.as_str();
        match (&self.scan.head, first) {
            (CrateHead::Crate, "crate") => Some((Kind::Crate, 1)),
            (CrateHead::Named(n), name) if name == n => Some((Kind::Crate, 1)),
            (CrateHead::Named(_), "crate") => None,
            (_, "self") => Some((Kind::Slf, 1)),
            (_, "super") => {
                let k = segs.iter().take_while(|s| s.text == "super").count();
                Some((Kind::Super(k), k))
            }
            _ => Some((Kind::Bare, 0)),
        }
    }

    /// How many leading source segments of `segs` name the old module path, if any do, and
    /// the absolute path they resolve to.
    fn matched(&self, segs: &[Seg], module: &[String], depth: usize) -> Option<usize> {
        let (kind, head_tokens) = self.classify(segs)?;
        let old = self.scan.rename.old;
        let base: Vec<String> = match kind {
            Kind::Crate => Vec::new(),
            Kind::Slf | Kind::Bare if self.scan.moved => return None,
            Kind::Slf => module.to_vec(),
            Kind::Super(k) => {
                if k > module.len() || (self.scan.moved && k <= depth) {
                    return None;
                }
                module[..module.len() - k].to_vec()
            }
            Kind::Bare => {
                let mut first = module.to_vec();
                first.push(segs[0].text.clone());
                if !self.scan.rename.modules.contains(&first) {
                    return None;
                }
                module.to_vec()
            }
        };
        let mut abs = base.clone();
        abs.extend(segs[head_tokens..].iter().map(|s| s.text.clone()));
        if !abs.starts_with(old) || base.len() > old.len() {
            return None;
        }
        Some(head_tokens + old.len() - base.len())
    }

    fn new_prefix(&self) -> String {
        let head = match self.scan.head {
            CrateHead::Crate => "crate",
            CrateHead::Named(n) => n.as_str(),
        };
        std::iter::once(head)
            .chain(self.scan.rename.new.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("::")
    }

    /// What to do with a path: respell its old-module prefix, spell a `super::` that climbs
    /// out of the moved file absolutely (after the move that position is a different
    /// module), or leave it.
    fn action(&self, segs: &[Seg], module: &[String], depth: usize) -> Action {
        if let Some(n) = self.matched(segs, module, depth) {
            return Action::Respell(n);
        }
        match self.classify(segs) {
            Some((Kind::Super(k), _)) if self.scan.moved && k > depth && k <= module.len() => {
                let ancestors = &module[..module.len() - k];
                let text = std::iter::once("crate")
                    .chain(ancestors.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join("::");
                Action::Absolute(k, text)
            }
            _ => Action::Keep,
        }
    }

    fn path(&mut self, node: Node<'_>, module: &[String], depth: usize) -> bool {
        let Some(segs) = self.flatten(node) else {
            return false;
        };
        match self.action(&segs, module, depth) {
            Action::Respell(n) => self.out.push(TextEdit {
                start: segs[0].start,
                end: segs[n - 1].end,
                new_text: self.new_prefix(),
            }),
            Action::Absolute(k, text) => self.out.push(TextEdit {
                start: segs[0].start,
                end: segs[k - 1].end,
                new_text: text,
            }),
            Action::Keep => {}
        }
        true
    }

    fn leaves(&self, node: Node<'_>, prefix: &[Seg], out: &mut Vec<Leaf>) -> Option<()> {
        let mut p = prefix.to_vec();
        match node.kind() {
            "scoped_use_list" => {
                if let Some(path) = node.child_by_field_name("path") {
                    p.extend(self.flatten(path)?);
                }
                let list = node.child_by_field_name("list")?;
                let mut cursor = list.walk();
                let items: Vec<Node<'_>> = list.named_children(&mut cursor).collect();
                items.into_iter().try_for_each(|c| self.leaves(c, &p, out))
            }
            "use_list" => {
                let mut cursor = node.walk();
                let items: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
                items.into_iter().try_for_each(|c| self.leaves(c, &p, out))
            }
            "use_as_clause" => {
                p.extend(self.flatten(node.child_by_field_name("path")?)?);
                let alias = self.src(node.child_by_field_name("alias")?).to_string();
                out.push(leaf(p, Some(alias), false));
                Some(())
            }
            "use_wildcard" => {
                let mut cursor = node.walk();
                let first = node.named_children(&mut cursor).next();
                if let Some(path) = first {
                    p.extend(self.flatten(path)?);
                }
                out.push(leaf(p, None, true));
                Some(())
            }
            "identifier" | "scoped_identifier" | "crate" | "self" | "super" => {
                p.extend(self.flatten(node)?);
                out.push(leaf(p, None, false));
                Some(())
            }
            _ => None,
        }
    }

    fn use_decl(&mut self, node: Node<'_>, module: &[String], depth: usize) {
        let Some(arg) = node.child_by_field_name("argument") else {
            return;
        };
        let mut leaves = Vec::new();
        if self.leaves(arg, &[], &mut leaves).is_none() || leaves.is_empty() {
            return;
        }
        let hits: Vec<Action> = leaves
            .iter()
            .map(|l| {
                if l.segs.is_empty() {
                    Action::Keep
                } else {
                    self.action(&l.segs, module, depth)
                }
            })
            .collect();
        let grouped = matches!(arg.kind(), "scoped_use_list" | "use_list");
        if !grouped {
            let leaf = &leaves[0];
            match &hits[0] {
                Action::Respell(n) => {
                    let exact = !leaf.glob && *n == leaf.segs.len();
                    let mut text = self.new_prefix();
                    text.push_str(&self.alias_suffix(leaf, exact));
                    self.out.push(TextEdit {
                        start: leaf.segs[0].start,
                        end: leaf.segs[n - 1].end,
                        new_text: text,
                    });
                }
                Action::Absolute(k, text) => self.out.push(TextEdit {
                    start: leaf.segs[0].start,
                    end: leaf.segs[k - 1].end,
                    new_text: text.clone(),
                }),
                Action::Keep => {}
            }
            return;
        }
        if hits.iter().all(|h| matches!(h, Action::Keep)) {
            return;
        }
        self.explode(node, &leaves, &hits);
    }

    /// ` as old_name` when the bare module is imported and its name changes.
    fn alias_suffix(&self, leaf: &Leaf, exact: bool) -> String {
        let r = self.scan.rename;
        let (old_name, new_name) = (r.old.last(), r.new.last());
        if exact && leaf.alias.is_none() && old_name != new_name {
            format!(" as {}", old_name.map_or("", String::as_str))
        } else {
            String::new()
        }
    }

    /// Replaces a grouped `use` with one `use` per leaf, the affected ones respelled.
    fn explode(&mut self, node: Node<'_>, leaves: &[Leaf], hits: &[Action]) {
        let vis = {
            let mut cursor = node.walk();
            let found = node
                .children(&mut cursor)
                .find(|c| c.kind() == "visibility_modifier");
            found.map_or(String::new(), |v| format!("{} ", self.src(v)))
        };
        let line_start = self.text[..node.start_byte()]
            .rfind('\n')
            .map_or(0, |i| i + 1);
        let indent: String = self.text[line_start..node.start_byte()]
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        let mut attrs = Vec::new();
        let mut prev = node.prev_sibling();
        while let Some(p) = prev.filter(|p| p.kind() == "attribute_item") {
            attrs.push(self.src(p).to_string());
            prev = p.prev_sibling();
        }
        attrs.reverse();
        let mut lines = Vec::new();
        for (i, (leaf, hit)) in leaves.iter().zip(hits).enumerate() {
            let mut parts: Vec<String> = leaf.segs.iter().map(|s| s.text.clone()).collect();
            let mut suffix = String::new();
            match hit {
                Action::Respell(n) => {
                    let exact = !leaf.glob && *n == leaf.segs.len();
                    suffix = self.alias_suffix(leaf, exact);
                    parts = std::iter::once(self.new_prefix())
                        .chain(leaf.segs[*n..].iter().map(|s| s.text.clone()))
                        .collect();
                }
                Action::Absolute(k, text) => {
                    parts = std::iter::once(text.clone())
                        .chain(leaf.segs[*k..].iter().map(|s| s.text.clone()))
                        .collect();
                }
                Action::Keep => {}
            }
            let mut path = parts.join("::");
            if leaf.glob {
                path = if path.is_empty() {
                    "*".into()
                } else {
                    format!("{path}::*")
                };
            }
            if let Some(alias) = &leaf.alias {
                path.push_str(&format!(" as {alias}"));
            }
            let mut line = String::new();
            if i > 0 {
                for a in &attrs {
                    line.push_str(&format!("{a}\n{indent}"));
                }
            }
            line.push_str(&format!("{vis}use {path}{suffix};"));
            lines.push(line);
        }
        self.out.push(TextEdit {
            start: node.start_byte(),
            end: node.end_byte(),
            new_text: lines.join(&format!("\n{indent}")),
        });
    }
}

/// A leaf, with a trailing `self` (`use a::{self}`) folded into its prefix.
fn leaf(mut segs: Vec<Seg>, alias: Option<String>, glob: bool) -> Leaf {
    if !glob && segs.len() > 1 && segs.last().is_some_and(|s| s.text == "self") {
        segs.pop();
    }
    Leaf { segs, alias, glob }
}

/// The `mod name;` declaration with its attributes and docs: the byte range of whole lines,
/// and the declaration's text with the name respelled.
pub(crate) struct Decl {
    /// Whole lines to remove.
    pub lines: std::ops::Range<usize>,
    /// The declaration text, without a trailing newline, named `new_name`.
    pub text: String,
    /// The module's name token, for an in-place rename.
    pub name: std::ops::Range<usize>,
}

/// Finds `mod name;` at the top level of `text`.
pub(crate) fn find_decl(text: &str, name: &str, new_name: &str) -> Option<Decl> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .ok()?;
    let tree = parser.parse(text, None)?;
    let root = tree.root_node();
    let mut cursor = root.walk();
    let item = root.children(&mut cursor).find(|c| {
        c.kind() == "mod_item"
            && c.child_by_field_name("body").is_none()
            && c.child_by_field_name("name")
                .is_some_and(|n| &text[n.start_byte()..n.end_byte()] == name)
    })?;
    let mut first = item;
    while let Some(p) = first.prev_sibling() {
        let doc = p.kind().ends_with("comment") && {
            let t = &text[p.start_byte()..p.end_byte()];
            t.starts_with("///") || t.starts_with("/**")
        };
        let contiguous = p.end_position().row + 1 >= first.start_position().row;
        if (p.kind() == "attribute_item" || doc) && contiguous {
            first = p;
        } else {
            break;
        }
    }
    let start = text[..first.start_byte()].rfind('\n').map_or(0, |i| i + 1);
    let end = text[item.end_byte()..]
        .find('\n')
        .map_or(text.len(), |i| item.end_byte() + i + 1);
    let name_node = item.child_by_field_name("name")?;
    let mut decl = text[start..item.end_byte()].to_string();
    let rel = name_node.start_byte() - start..name_node.end_byte() - start;
    decl.replace_range(rel, new_name);
    Some(Decl {
        lines: start..end,
        text: decl,
        name: name_node.start_byte()..name_node.end_byte(),
    })
}

/// Where a new `mod x;` goes: after the last top-level `mod y;` (and whether there is one),
/// else at the end.
pub(crate) fn insertion_point(text: &str) -> (usize, bool) {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("tree-sitter-rust matches the tree-sitter version");
    let Some(tree) = parser.parse(text, None) else {
        return (text.len(), false);
    };
    let root = tree.root_node();
    let mut cursor = root.walk();
    let last = root
        .children(&mut cursor)
        .filter(|c| c.kind() == "mod_item" && c.child_by_field_name("body").is_none())
        .last();
    match last {
        Some(m) => (
            text[m.end_byte()..]
                .find('\n')
                .map_or(text.len(), |i| m.end_byte() + i + 1),
            true,
        ),
        None => (text.len(), false),
    }
}

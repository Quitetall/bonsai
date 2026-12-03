//! Module references, read from the syntax tree: every way a file names another module by a
//! string literal.
//!
//! Covered: `import … from 'x'`, `import 'x'`, `import x = require('x')`, `export … from 'x'`
//! (including `export * from`), `import('x')`, `require('x')`, and `import('x')` in a type
//! position (`typeof import('x')`). A call whose argument is not a plain string (a template
//! with substitutions, a variable) names nothing a static tool can follow and is left out.

use tree_sitter::Node;

/// The syntax a module reference was written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImportForm {
    /// `import … from 'x'` and `import 'x'`.
    Import,
    /// `export … from 'x'`: the file re-exports from the module.
    ReExport,
    /// `import('x')`, loaded at run time.
    Dynamic,
    /// `require('x')` and `import x = require('x')`.
    Require,
}

/// One module reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportStmt {
    /// 1-based line.
    pub line: u32,
    /// The specifier as written (`./a`, `@scope/pkg/sub`, `node:fs`).
    pub spec: String,
    /// How it was written.
    pub form: ImportForm,
    /// Erased at run time: `import type …`, `export type …`, `import { type A }` with nothing
    /// else imported, and `import('x')` in a type position.
    pub type_only: bool,
    /// Byte range of the specifier's text in the file, quotes excluded.
    pub range: std::ops::Range<usize>,
}

/// Every module reference in the tree, in source order, at any nesting depth.
pub(super) fn collect(root: &Node<'_>, src: &[u8]) -> Vec<ImportStmt> {
    let mut out = Vec::new();
    // Explicit stack: generated code can nest deeply and parser threads have small stacks.
    let mut stack = vec![(*root, false)];
    while let Some((node, in_type)) = stack.pop() {
        match node.kind() {
            "import_statement" => {
                import(&node, src, &mut out);
                continue;
            }
            "export_statement" if node.child_by_field_name("source").is_some() => {
                if let Some((spec, range)) = string_source(node.child_by_field_name("source"), src)
                {
                    out.push(ImportStmt {
                        line: line(&node),
                        spec,
                        range,
                        form: ImportForm::ReExport,
                        type_only: has_token(&node, "type") || star_type(&node, src),
                    });
                }
                continue;
            }
            "call_expression" => call(&node, src, in_type, &mut out),
            _ => {}
        }
        let in_type = in_type
            || matches!(
                node.kind(),
                "type_query" | "type_annotation" | "type_alias_declaration" | "type_arguments"
            );
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        // Reverse so the stack pops in source order.
        stack.extend(children.into_iter().rev().map(|c| (c, in_type)));
    }
    out
}

fn line(node: &Node<'_>) -> u32 {
    node.start_position().row as u32 + 1
}

/// The text of a `string` node without its quotes.
fn string_value(node: &Node<'_>, src: &[u8]) -> String {
    let text = node.utf8_text(src).unwrap_or_default();
    text.get(1..text.len().saturating_sub(1))
        .unwrap_or_default()
        .to_string()
}

/// The text of `source` when it is a string literal, with its byte range inside the quotes.
fn string_source(source: Option<Node<'_>>, src: &[u8]) -> Option<(String, std::ops::Range<usize>)> {
    source
        .filter(|s| s.kind() == "string")
        .map(|s| (string_value(&s, src), inner(&s)))
}

/// The byte range of a string literal's contents, quotes excluded.
fn inner(node: &Node<'_>) -> std::ops::Range<usize> {
    let (start, end) = (node.start_byte(), node.end_byte());
    if end >= start + 2 {
        start + 1..end - 1
    } else {
        start..start
    }
}

/// `export type * from 'x'` (TypeScript 5.0) is not in the tree-sitter-typescript grammar: the
/// statement parses with an `ERROR` child holding the `type` keyword. The edge is intact, the
/// file is still reported as having parse errors.
fn star_type(node: &Node<'_>, src: &[u8]) -> bool {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .any(|c| c.is_error() && c.utf8_text(src) == Ok("type"));
    found
}

/// Whether `node` has an unnamed child token spelled `kind` (`type` in `import type`).
fn has_token(node: &Node<'_>, kind: &str) -> bool {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).any(|c| c.kind() == kind);
    found
}

fn import(node: &Node<'_>, src: &[u8], out: &mut Vec<ImportStmt>) {
    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
    let require = children
        .iter()
        .find(|c| c.kind() == "import_require_clause");
    let (form, source) = match require {
        Some(clause) => (ImportForm::Require, clause.child_by_field_name("source")),
        None => (ImportForm::Import, node.child_by_field_name("source")),
    };
    let type_only = has_token(node, "type") || only_type_specifiers(&children);
    if let Some((spec, range)) = string_source(source, src) {
        out.push(ImportStmt {
            line: line(node),
            spec,
            range,
            form,
            type_only,
        });
    }
}

/// `import { type A, type B } from 'x'`: nothing but type-marked named specifiers.
fn only_type_specifiers(children: &[Node<'_>]) -> bool {
    let Some(clause) = children.iter().find(|c| c.kind() == "import_clause") else {
        return false;
    };
    let mut cursor = clause.walk();
    let parts: Vec<Node<'_>> = clause.named_children(&mut cursor).collect();
    let [named] = parts.as_slice() else {
        return false;
    };
    if named.kind() != "named_imports" {
        return false;
    }
    let mut cursor = named.walk();
    let specs: Vec<Node<'_>> = named
        .named_children(&mut cursor)
        .filter(|s| s.kind() == "import_specifier")
        .collect();
    !specs.is_empty() && specs.iter().all(|s| has_token(s, "type"))
}

fn call(node: &Node<'_>, src: &[u8], in_type: bool, out: &mut Vec<ImportStmt>) {
    let Some(func) = node.child_by_field_name("function") else {
        return;
    };
    let form = match func.kind() {
        "import" => ImportForm::Dynamic,
        "identifier" if func.utf8_text(src) == Ok("require") => ImportForm::Require,
        _ => return,
    };
    let Some(args) = node.child_by_field_name("arguments") else {
        return;
    };
    let mut cursor = args.walk();
    let first = args.named_children(&mut cursor).next();
    if let Some(s) = first.filter(|a| a.kind() == "string") {
        out.push(ImportStmt {
            line: line(node),
            spec: string_value(&s, src),
            range: inner(&s),
            form,
            type_only: in_type && form == ImportForm::Dynamic,
        });
    }
}

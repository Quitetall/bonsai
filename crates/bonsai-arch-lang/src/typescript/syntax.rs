//! TypeScript and JavaScript syntax facts from one file, via tree-sitter-typescript.
//!
//! `.ts`, `.mts`, `.cts` and `.d.ts` files use the TypeScript grammar; `.tsx`, `.js`, `.jsx`,
//! `.mjs` and `.cjs` use the TSX grammar, which reads plain JavaScript (and JSX in `.js`
//! files, common in React code) without a second dependency. The only JavaScript the TSX
//! grammar rejects is Flow annotations, which show up as `has_errors`.
//!
//! Items are the top-level functions (`function f`, `const f = () => …`), classes, interfaces
//! ([`ItemKind::Trait`]), type aliases, enums, `const`s (and `let`/`var`, as
//! [`ItemKind::Static`]), `namespace`/`declare module` blocks, and imports and re-exports
//! ([`ItemKind::Use`], private for an import, public for a re-export). Methods of classes and
//! interfaces are items with the owner in [`Item::inline_modules`]; so are the contents of a
//! namespace. Constructors, fields (other than arrow-function fields), enum members, and
//! functions nested in functions are not items, and neither is anything inside a
//! `describe`/`it`/`test` call.
//!
//! Visibility: `Public` when exported (`export`, `export default`, `export { x }`,
//! `module.exports = { x }`, `exports.x =`), else `Private`. A member is `Restricted` when
//! marked `private` or `protected` or named `#x`, and otherwise as visible as its owner.
//! Docs: a `/** … */` comment directly above the declaration (plain comments may sit between)
//! is `DocState::Outer`; a leading `/** … */` marked `@fileoverview`/`@file`/`@module`, or
//! followed by a blank line, documents the file ([`ParsedFile::inner_doc`]). Decorators are
//! kept as written in [`Item::attrs`].

use super::exports::{exported_names, file_doc};
use super::imports::{self, ImportStmt};
use crate::item::{DocState, Item, ItemKind, Span, Visibility};
use std::collections::HashSet;
use tree_sitter::{Node, Parser};

/// Which grammar reads a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// `.ts`, `.mts`, `.cts`, `.d.ts`.
    TypeScript,
    /// `.tsx` and every JavaScript extension.
    Tsx,
}

impl Dialect {
    /// The grammar for `path`'s extension; `None` when it is not a source file.
    pub fn of(path: &str) -> Option<Dialect> {
        let ext = path.rsplit_once('.')?.1;
        match ext {
            "ts" | "mts" | "cts" => Some(Dialect::TypeScript),
            "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some(Dialect::Tsx),
            _ => None,
        }
    }
}

/// Everything Bonsai reads from one source file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedFile {
    /// Functions, classes, interfaces, types, enums, constants, namespaces, their methods,
    /// and imports.
    pub items: Vec<Item>,
    /// Every module reference at any nesting depth, in source order.
    pub imports: Vec<ImportStmt>,
    /// The file opens with a file-level doc comment.
    pub inner_doc: bool,
    /// tree-sitter could not parse part of the file; facts from it are best-effort.
    pub has_errors: bool,
}

/// Parses `text`. `file_in_test` marks every item as test code (a file in a test role).
pub fn parse(text: &str, dialect: Dialect, file_in_test: bool) -> ParsedFile {
    let language = match dialect {
        Dialect::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        Dialect::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
    };
    let mut parser = Parser::new();
    parser
        .set_language(&language.into())
        .expect("tree-sitter-typescript matches the tree-sitter version");
    let Some(tree) = parser.parse(text, None) else {
        return ParsedFile {
            has_errors: true,
            ..ParsedFile::default()
        };
    };
    let root = tree.root_node();
    let src = text.as_bytes();
    let mut out = ParsedFile {
        imports: imports::collect(&root, src),
        inner_doc: file_doc(&root, src),
        has_errors: root.has_error(),
        ..ParsedFile::default()
    };
    let ctx = Ctx {
        src,
        container: Vec::new(),
        in_test: file_in_test,
        exported: exported_names(&root, src),
        top: true,
    };
    visit(&root, &ctx, &mut out);
    out
}

struct Ctx<'a> {
    src: &'a [u8],
    /// Enclosing class, interface and namespace names, outermost first.
    container: Vec<String>,
    in_test: bool,
    /// Top-level names exported by `export { x }`, `export default x`, `module.exports`.
    exported: HashSet<String>,
    /// Statements of the file itself, where `exported` applies.
    top: bool,
}

impl Ctx<'_> {
    fn text(&self, node: &Node<'_>) -> String {
        node.utf8_text(self.src).unwrap_or_default().to_string()
    }

    fn inside(&self, name: &str) -> Ctx<'_> {
        let mut container = self.container.clone();
        container.push(name.to_string());
        Ctx {
            src: self.src,
            container,
            in_test: self.in_test,
            exported: HashSet::new(),
            top: false,
        }
    }
}

/// One declaration being turned into items.
struct Decl<'t> {
    /// The statement: the `export_statement` when there is one, else the declaration itself.
    outer: Node<'t>,
    exported: bool,
}

fn visit(parent: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let mut cursor = parent.walk();
    let children: Vec<Node<'_>> = parent.named_children(&mut cursor).collect();
    for node in children {
        match node.kind() {
            "export_statement" => export(&node, ctx, out),
            "import_statement" => {
                let name = node
                    .child_by_field_name("source")
                    .map(|s| unquote(&ctx.text(&s)))
                    .unwrap_or_default();
                use_item(&node, name, Visibility::Private, ctx, out);
            }
            "expression_statement" => {
                // `namespace N {}` is an expression statement wrapping an `internal_module`.
                let mut c = node.walk();
                let inner = node
                    .named_children(&mut c)
                    .find(|n| matches!(n.kind(), "internal_module" | "module"));
                if let Some(inner) = inner {
                    let decl = Decl {
                        outer: node,
                        exported: false,
                    };
                    declaration(&inner, &decl, ctx, out);
                }
            }
            _ => {
                let decl = Decl {
                    outer: node,
                    exported: false,
                };
                declaration(&node, &decl, ctx, out);
            }
        }
    }
}

fn export(node: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    if let Some(source) = node.child_by_field_name("source") {
        use_item(
            node,
            unquote(&ctx.text(&source)),
            Visibility::Public,
            ctx,
            out,
        );
        return;
    }
    let decl = Decl {
        outer: *node,
        exported: true,
    };
    if let Some(inner) = node.child_by_field_name("declaration") {
        declaration(&inner, &decl, ctx, out);
    } else if let Some(value) = node.child_by_field_name("value") {
        // `export default function () {}` / `export default class {}`; a bare expression
        // (`export default x`) declares nothing.
        if matches!(
            value.kind(),
            "function_expression"
                | "generator_function"
                | "arrow_function"
                | "class"
                | "function_declaration"
        ) {
            declaration(&value, &decl, ctx, out);
        }
    }
}

fn use_item(
    node: &Node<'_>,
    name: String,
    visibility: Visibility,
    ctx: &Ctx<'_>,
    out: &mut ParsedFile,
) {
    out.items.push(Item {
        kind: ItemKind::Use,
        name,
        inline_modules: ctx.container.clone(),
        span: Span::of(node),
        body: None,
        visibility,
        doc: DocState::Missing,
        in_test: ctx.in_test,
        attrs: Vec::new(),
        string_refs: Vec::new(),
        trait_name: None,
        bases: Vec::new(),
    });
}

/// Turns one declaration node into items (and recurses into class, interface and namespace
/// bodies).
fn declaration(node: &Node<'_>, decl: &Decl<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let name_of = |n: &Node<'_>| n.child_by_field_name("name").map(|x| ctx.text(&x));
    let visibility = |name: &str| {
        if decl.exported || (ctx.top && ctx.exported.contains(name)) {
            Visibility::Public
        } else {
            Visibility::Private
        }
    };
    match node.kind() {
        "ambient_declaration" => {
            let mut c = node.walk();
            let inner = node.named_children(&mut c).find(|n| n.kind() != "comment");
            if let Some(inner) = inner {
                declaration(&inner, decl, ctx, out);
            }
        }
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            let name = name_of(node).unwrap_or_default();
            let item = make(
                ItemKind::Function,
                name.clone(),
                node,
                decl,
                ctx,
                visibility(&name),
            );
            push_function(item, node.kind() == "function_signature", out);
        }
        "function_expression" | "generator_function" | "arrow_function" => {
            let name = name_of(node).unwrap_or_else(|| "default".into());
            let item = make(
                ItemKind::Function,
                name.clone(),
                node,
                decl,
                ctx,
                visibility(&name),
            );
            out.items.push(item);
        }
        "class_declaration" | "abstract_class_declaration" | "class" => {
            let name = name_of(node).unwrap_or_else(|| "default".into());
            let mut item = make(
                ItemKind::Class,
                name.clone(),
                node,
                decl,
                ctx,
                visibility(&name),
            );
            item.bases = class_bases(node, ctx);
            let vis = item.visibility;
            out.items.push(item);
            if let Some(body) = node.child_by_field_name("body") {
                members(&body, vis, &ctx.inside(&name), out);
            }
        }
        "interface_declaration" => {
            let name = name_of(node).unwrap_or_default();
            let mut item = make(
                ItemKind::Trait,
                name.clone(),
                node,
                decl,
                ctx,
                visibility(&name),
            );
            let mut c = node.walk();
            item.bases = node
                .named_children(&mut c)
                .filter(|n| n.kind() == "extends_type_clause")
                .flat_map(|clause| {
                    let mut cc = clause.walk();
                    clause
                        .children_by_field_name("type", &mut cc)
                        .map(|t| ctx.text(&t))
                        .collect::<Vec<_>>()
                })
                .collect();
            let vis = item.visibility;
            out.items.push(item);
            if let Some(body) = node.child_by_field_name("body") {
                members(&body, vis, &ctx.inside(&name), out);
            }
        }
        "type_alias_declaration" | "enum_declaration" => {
            let kind = if node.kind() == "enum_declaration" {
                ItemKind::Enum
            } else {
                ItemKind::TypeAlias
            };
            let name = name_of(node).unwrap_or_default();
            out.items
                .push(make(kind, name.clone(), node, decl, ctx, visibility(&name)));
        }
        "lexical_declaration" | "variable_declaration" => variables(node, decl, ctx, out),
        "internal_module" | "module" => {
            let name = node
                .child_by_field_name("name")
                .map(|n| unquote(&ctx.text(&n)))
                .unwrap_or_default();
            let item = make(
                ItemKind::Module,
                name.clone(),
                node,
                decl,
                ctx,
                visibility(&name),
            );
            out.items.push(item);
            if let Some(body) = node.child_by_field_name("body") {
                visit(&body, &ctx.inside(&name), out);
            }
        }
        _ => {}
    }
}

fn variables(node: &Node<'_>, decl: &Decl<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let is_const = node.kind() == "lexical_declaration"
        && node.child(0).is_some_and(|k| ctx.text(&k) == "const");
    let mut cursor = node.walk();
    for var in node.named_children(&mut cursor) {
        if var.kind() != "variable_declarator" {
            continue;
        }
        let Some(name) = var
            .child_by_field_name("name")
            .filter(|n| n.kind() == "identifier")
            .map(|n| ctx.text(&n))
        else {
            continue; // a destructuring pattern names no single item
        };
        let value = var.child_by_field_name("value");
        let function = value.filter(|v| {
            matches!(
                v.kind(),
                "arrow_function" | "function_expression" | "function" | "generator_function"
            )
        });
        let kind = match (function, is_const) {
            (Some(_), _) => ItemKind::Function,
            (None, true) => ItemKind::Const,
            (None, false) => ItemKind::Static,
        };
        let vis = if decl.exported || (ctx.top && ctx.exported.contains(&name)) {
            Visibility::Public
        } else {
            Visibility::Private
        };
        let mut item = make(kind, name, node, decl, ctx, vis);
        item.body = function
            .and_then(|f| f.child_by_field_name("body"))
            .as_ref()
            .map(Span::of);
        out.items.push(item);
    }
}

/// Methods of a class or interface body, and class fields holding functions.
fn members(body: &Node<'_>, owner_vis: Visibility, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        let kind = match member.kind() {
            "method_definition" | "abstract_method_signature" => ItemKind::Method,
            "method_signature" if body.kind() == "interface_body" => ItemKind::TraitMethod,
            "method_signature" => ItemKind::Method,
            "public_field_definition"
                if member.child_by_field_name("value").is_some_and(|v| {
                    matches!(v.kind(), "arrow_function" | "function_expression")
                }) =>
            {
                ItemKind::Method
            }
            _ => continue,
        };
        let Some(name_node) = member.child_by_field_name("name") else {
            continue;
        };
        let name = ctx.text(&name_node);
        if name == "constructor" {
            continue;
        }
        let mut c = member.walk();
        let modifier = member
            .named_children(&mut c)
            .find(|n| n.kind() == "accessibility_modifier")
            .map(|m| ctx.text(&m));
        let visibility = match modifier.as_deref() {
            Some("private" | "protected") => Visibility::Restricted,
            Some("public") => Visibility::Public,
            _ if name_node.kind() == "private_property_identifier" => Visibility::Restricted,
            _ => owner_vis,
        };
        let decl = Decl {
            outer: member,
            exported: false,
        };
        let mut item = make(kind, name, &member, &decl, ctx, visibility);
        let value = member.child_by_field_name("value");
        item.body = member
            .child_by_field_name("body")
            .or_else(|| value.and_then(|v| v.child_by_field_name("body")))
            .as_ref()
            .map(Span::of);
        out.items.push(item);
    }
}

/// An item with the facts every kind shares: span, docs and decorators from the statement.
fn make(
    kind: ItemKind,
    name: String,
    node: &Node<'_>,
    decl: &Decl<'_>,
    ctx: &Ctx<'_>,
    visibility: Visibility,
) -> Item {
    let (doc, mut attrs) = leading(&decl.outer, ctx.src);
    // `@Dec class A {}` carries its decorators on the class itself.
    if decl.outer.id() != node.id() {
        attrs.extend(decorators(node, ctx.src));
    }
    Item {
        kind,
        name,
        inline_modules: ctx.container.clone(),
        span: Span::of(&decl.outer),
        body: node.child_by_field_name("body").as_ref().map(Span::of),
        visibility,
        doc,
        in_test: ctx.in_test,
        attrs,
        string_refs: Vec::new(),
        trait_name: None,
        bases: Vec::new(),
    }
}

/// An overload signature is dropped when the implementation (or another signature) of the
/// same function is already there; an implementation replaces the signatures before it and
/// inherits their docs when it has none.
fn push_function(mut item: Item, is_signature: bool, out: &mut ParsedFile) {
    let same = |i: &Item| {
        i.kind == ItemKind::Function
            && i.name == item.name
            && i.inline_modules == item.inline_modules
    };
    if is_signature {
        if !out.items.iter().any(same) {
            out.items.push(item);
        }
        return;
    }
    if let Some(pos) = out.items.iter().position(same) {
        let earlier = out.items.remove(pos);
        if !item.doc.is_documented() {
            item.doc = earlier.doc;
        }
        if earlier.visibility > item.visibility {
            item.visibility = earlier.visibility;
        }
    }
    out.items.push(item);
}

fn decorators(node: &Node<'_>, src: &[u8]) -> Vec<String> {
    let mut cursor = node.walk();
    node.children_by_field_name("decorator", &mut cursor)
        .filter_map(|d| d.utf8_text(src).ok().map(String::from))
        .collect()
}

fn class_bases(node: &Node<'_>, ctx: &Ctx<'_>) -> Vec<String> {
    let mut cursor = node.walk();
    let Some(heritage) = node
        .named_children(&mut cursor)
        .find(|n| n.kind() == "class_heritage")
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut c = heritage.walk();
    for clause in heritage.named_children(&mut c) {
        let mut cc = clause.walk();
        match clause.kind() {
            "extends_clause" => out.extend(
                clause
                    .children_by_field_name("value", &mut cc)
                    .map(|v| ctx.text(&v)),
            ),
            "implements_clause" => out.extend(clause.named_children(&mut cc).map(|v| ctx.text(&v))),
            _ => {}
        }
    }
    out
}

/// The doc state and decorators of a statement: decorators on the node itself or standing
/// just before it (class members), then the comments directly above those.
fn leading(outer: &Node<'_>, src: &[u8]) -> (DocState, Vec<String>) {
    let mut first_row = outer.start_position().row;
    let mut prev = outer.prev_sibling();
    let mut before = Vec::new();
    while let Some(d) = prev.filter(|d| d.kind() == "decorator") {
        before.push(d.utf8_text(src).unwrap_or_default().to_string());
        first_row = d.start_position().row;
        prev = d.prev_sibling();
    }
    before.reverse();
    before.extend(decorators(outer, src));
    while let Some(c) = prev.filter(|c| c.kind() == "comment") {
        if c.end_position().row + 1 < first_row {
            break;
        }
        let text = c.utf8_text(src).unwrap_or_default();
        if text.starts_with("/**") && !text.starts_with("/**/") {
            return (DocState::Outer, before);
        }
        first_row = c.start_position().row;
        prev = c.prev_sibling();
    }
    (DocState::Missing, before)
}

fn unquote(text: &str) -> String {
    text.trim_matches(['"', '\'', '`']).to_string()
}

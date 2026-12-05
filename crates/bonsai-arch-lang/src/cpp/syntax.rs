//! C and C++ syntax facts from one file, via tree-sitter-c and tree-sitter-cpp.
//!
//! `.c` files use the C grammar. Every other extension, `.h` included, uses the C++ grammar
//! (a header is parsed as C++ unless the build says otherwise; the build is not consulted
//! here). A `.h` file that has syntax errors as C++ is read again as C and the cleaner
//! reading wins, so plain C headers that use C++ keywords as identifiers still parse.
//!
//! Items: functions (a declaration has no [`Item::body`], a definition has), methods (in-class
//! members, and out-of-line `A::f` definitions whose qualifier starts with an uppercase letter
//! or is the constructor or destructor name), `class`/`struct`/`union`/`enum` definitions
//! (forward declarations are not items), namespaces ([`ItemKind::Module`]), `typedef` and
//! `using X = …` ([`ItemKind::TypeAlias`]; `typedef struct { … } T;` also yields a struct
//! named `T`), macros ([`ItemKind::Macro`]; include guards are not), and `#include`s
//! ([`ItemKind::Use`]). Variables and enumerators are not items. Function bodies are not
//! entered. `extern "C" { … }` is transparent.
//!
//! Before parsing, `conditionals::active_text` blanks branches proven inactive from the build's
//! `-D` flags and platform. Preprocessor conditionals that remain are followed on every branch
//! (so a declaration in both arms of an `#if`/`#else` appears twice) except that an `#if 0` body is skipped and an `#if 1`
//! drops its `#else`. Items inside ERROR nodes are recovered best-effort; `has_errors` is
//! set whenever tree-sitter reports one.
//!
//! Visibility: a `static` free function or a member of an anonymous namespace is `Private`;
//! class members follow `public:` (`Public`), `protected:` (`Restricted`) and `private:`
//! (`Private`, the default for `class`; `struct` and `union` default to public), never more
//! visible than the class; macros in a source file are `Private`; everything else is
//! `Public`. Docs: a Doxygen comment (`/** */`, `/*! */`, `///`, `//!`) directly above.

use super::decls;
use super::docs::{file_doc, leading};
use super::includes::{IncludeForm, IncludeStmt};
use crate::item::{DocState, Item, ItemKind, Span, Visibility};
use std::cell::Cell;
use tree_sitter::{Node, Parser};

/// Which grammar reads a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// `.c`.
    C,
    /// `.h`: C++, falling back to C when that reads cleaner.
    Header,
    /// Every other C++ extension.
    Cpp,
}

impl Dialect {
    /// The grammar for `path`'s extension; `None` when it is not a C/C++ source file.
    pub fn of(path: &str) -> Option<Dialect> {
        match path.rsplit_once('.')?.1 {
            "c" => Some(Dialect::C),
            "h" => Some(Dialect::Header),
            "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "ipp" | "inl" => Some(Dialect::Cpp),
            _ => None,
        }
    }
}

/// Everything Bonsai reads from one source file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedFile {
    /// Functions, methods, types, namespaces, aliases, macros and includes.
    pub items: Vec<Item>,
    /// Every `#include`, in source order, outside `#if 0` bodies.
    pub includes: Vec<IncludeStmt>,
    /// The file opens with a file-level Doxygen comment.
    pub inner_doc: bool,
    /// tree-sitter could not parse part of the file; facts from it are best-effort.
    pub has_errors: bool,
}

/// State of a class body being read.
pub(super) struct ClassState {
    /// The current access: moved by `public:` and friends.
    pub access: Cell<Visibility>,
    /// How visible the class itself is.
    pub owner: Visibility,
}

/// Where the visitor is.
pub(super) struct Ctx<'a> {
    pub src: &'a [u8],
    /// Enclosing namespaces and classes, outermost first.
    pub container: Vec<String>,
    /// Inside an anonymous namespace.
    pub private: bool,
    /// The file is a header.
    pub header: bool,
    /// Inside a class body.
    pub class: Option<ClassState>,
}

impl Ctx<'_> {
    pub(super) fn text(&self, node: &Node<'_>) -> String {
        node.utf8_text(self.src).unwrap_or_default().to_string()
    }

    /// Visibility of a declaration here; `is_static` is C internal linkage.
    pub(super) fn visibility(&self, is_static: bool) -> Visibility {
        match &self.class {
            Some(c) => c.access.get().min(c.owner),
            None if self.private || is_static => Visibility::Private,
            None => Visibility::Public,
        }
    }

    /// The context one namespace or class deeper.
    pub(super) fn inside(
        &self,
        segments: &[String],
        private: bool,
        class: Option<ClassState>,
    ) -> Ctx<'_> {
        let mut container = self.container.clone();
        container.extend(segments.iter().cloned());
        Ctx {
            src: self.src,
            container,
            private: self.private || private,
            header: self.header,
            class,
        }
    }
}

/// Parses `text`.
pub fn parse(text: &str, dialect: Dialect) -> ParsedFile {
    match dialect {
        Dialect::C => parse_as(text, false, false),
        Dialect::Cpp => parse_as(text, true, false),
        Dialect::Header => {
            let cpp = parse_as(text, true, true);
            if !cpp.has_errors {
                return cpp;
            }
            let c = parse_as(text, false, true);
            if c.has_errors {
                cpp
            } else {
                c
            }
        }
    }
}

fn parse_as(text: &str, cpp: bool, header: bool) -> ParsedFile {
    let language: tree_sitter::Language = if cpp {
        tree_sitter_cpp::LANGUAGE.into()
    } else {
        tree_sitter_c::LANGUAGE.into()
    };
    let mut parser = Parser::new();
    parser
        .set_language(&language)
        .expect("tree-sitter-c and tree-sitter-cpp match the tree-sitter version");
    let Some(tree) = parser.parse(text, None) else {
        return ParsedFile {
            has_errors: true,
            ..ParsedFile::default()
        };
    };
    let root = tree.root_node();
    let src = text.as_bytes();
    let mut out = ParsedFile {
        inner_doc: file_doc(&root, src),
        has_errors: root.has_error(),
        ..ParsedFile::default()
    };
    let ctx = Ctx {
        src,
        container: Vec::new(),
        private: false,
        header,
        class: None,
    };
    visit_children(&root, &ctx, &mut out);
    out
}

/// A finished item with the facts every kind shares.
#[allow(clippy::too_many_arguments)]
pub(super) fn make(
    kind: ItemKind,
    name: String,
    outer: &Node<'_>,
    body: Option<&Node<'_>>,
    visibility: Visibility,
    ctx: &Ctx<'_>,
    qualifiers: &[String],
    bases: Vec<String>,
) -> Item {
    let mut inline_modules = ctx.container.clone();
    inline_modules.extend(qualifiers.iter().cloned());
    Item {
        kind,
        name,
        inline_modules,
        span: Span::of(outer),
        body: body.map(Span::of),
        visibility,
        doc: leading(outer, ctx.src),
        in_test: false,
        attrs: Vec::new(),
        string_refs: Vec::new(),
        trait_name: None,
        bases,
    }
}

pub(super) fn visit_children(parent: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let mut cursor = parent.walk();
    let children: Vec<Node<'_>> = parent.named_children(&mut cursor).collect();
    for node in children {
        visit(&node, &node, ctx, out);
    }
}

/// One statement-level node. `outer` is the node whose span and doc comment the item takes
/// (the `template<…>` wrapper when there is one).
pub(super) fn visit(node: &Node<'_>, outer: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    match node.kind() {
        "preproc_include" => include(node, ctx, out),
        "preproc_if" | "preproc_ifdef" | "preproc_elif" | "preproc_elifdef" | "preproc_else" => {
            conditional(node, ctx, out)
        }
        "preproc_def" | "preproc_function_def" => macro_item(node, ctx, None, out),
        "namespace_definition" => namespace(node, outer, ctx, out),
        "linkage_specification" => match node.child_by_field_name("body") {
            Some(body) if body.kind() == "declaration_list" => visit_children(&body, ctx, out),
            Some(body) => visit(&body, &body, ctx, out),
            None => {}
        },
        "template_declaration" => {
            let mut cursor = node.walk();
            let inner = node
                .named_children(&mut cursor)
                .filter(|n| !matches!(n.kind(), "template_parameter_list" | "comment"))
                .last();
            if let Some(inner) = inner {
                visit(&inner, node, ctx, out);
            }
        }
        "access_specifier" => {
            if let Some(class) = &ctx.class {
                class.access.set(match ctx.text(node).as_str() {
                    "public" => Visibility::Public,
                    "protected" => Visibility::Restricted,
                    _ => Visibility::Private,
                });
            }
        }
        "function_definition"
        | "declaration"
        | "field_declaration"
        | "type_definition"
        | "alias_declaration"
        | "class_specifier"
        | "struct_specifier"
        | "union_specifier"
        | "enum_specifier" => decls::declaration(node, outer, ctx, out),
        // Recover what is readable around a parse error (a macro-prefixed declaration).
        "ERROR" => visit_children(node, ctx, out),
        _ => {}
    }
}

fn include(node: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let Some(path) = node.child_by_field_name("path") else {
        return;
    };
    let text = ctx.text(&path);
    let (form, spec) = match path.kind() {
        "string_literal" => (IncludeForm::Quote, text.trim_matches('"').to_string()),
        "system_lib_string" => (
            IncludeForm::Angle,
            text.trim_start_matches('<')
                .trim_end_matches('>')
                .to_string(),
        ),
        _ => (IncludeForm::Computed, text),
    };
    out.includes.push(IncludeStmt {
        line: node.start_position().row as u32 + 1,
        spec: spec.clone(),
        form,
    });
    let mut item = make(
        ItemKind::Use,
        spec,
        node,
        None,
        Visibility::Private,
        ctx,
        &[],
        Vec::new(),
    );
    item.doc = DocState::Missing;
    out.items.push(item);
}

/// An `#if`-family node: its body (unless dead), then the `#else`/`#elif` chain.
fn conditional(node: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let condition = node.child_by_field_name("condition");
    let text = condition.map(|c| ctx.text(&c)).unwrap_or_default();
    let literal = text.trim().trim_matches(['(', ')']).trim();
    let is_if = node.kind() == "preproc_if";
    let dead = is_if && literal == "0";
    let always = is_if && literal == "1";
    let alternative = node.child_by_field_name("alternative");
    let name = node.child_by_field_name("name");
    // `#ifndef X_H` / `#define X_H`: the guard is not a macro anyone defines on purpose.
    let guard = (node.kind() == "preproc_ifdef"
        && node.child(0).is_some_and(|c| c.kind() == "#ifndef"))
    .then(|| name.map(|n| ctx.text(&n)))
    .flatten();
    if !dead {
        let mut cursor = node.walk();
        let children: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
        for child in children {
            let skip = [condition, name, alternative]
                .iter()
                .flatten()
                .any(|n| n.id() == child.id());
            if skip {
                continue;
            }
            if child.kind() == "preproc_def" && guard.is_some() {
                macro_item(&child, ctx, guard.as_deref(), out);
            } else {
                visit(&child, &child, ctx, out);
            }
        }
    }
    if let Some(alt) = alternative.filter(|_| !always) {
        conditional(&alt, ctx, out);
    }
}

/// A `#define`. `guard` is the include-guard name to leave out.
fn macro_item(node: &Node<'_>, ctx: &Ctx<'_>, guard: Option<&str>, out: &mut ParsedFile) {
    let Some(name) = node.child_by_field_name("name").map(|n| ctx.text(&n)) else {
        return;
    };
    if guard == Some(name.as_str()) && node.child_by_field_name("value").is_none() {
        return;
    }
    let vis = if ctx.header {
        Visibility::Public
    } else {
        Visibility::Private
    };
    out.items.push(make(
        ItemKind::Macro,
        name,
        node,
        None,
        vis,
        ctx,
        &[],
        Vec::new(),
    ));
}

fn namespace(node: &Node<'_>, outer: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let name = node.child_by_field_name("name").map(|n| ctx.text(&n));
    let anonymous = name.is_none();
    let segments: Vec<String> = match &name {
        Some(n) => n.split("::").map(|s| s.trim().to_string()).collect(),
        None => vec!["(anonymous)".into()],
    };
    let body = node.child_by_field_name("body");
    let vis = ctx.visibility(false);
    let vis = if anonymous { Visibility::Private } else { vis };
    out.items.push(make(
        ItemKind::Module,
        name.unwrap_or_else(|| "(anonymous)".into()),
        outer,
        body.as_ref(),
        vis,
        ctx,
        &[],
        Vec::new(),
    ));
    if let Some(body) = body {
        let inner = ctx.inside(&segments, anonymous, None);
        visit_children(&body, &inner, out);
    }
}

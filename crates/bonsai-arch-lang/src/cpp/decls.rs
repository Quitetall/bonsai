//! Declarations: functions and methods, class/struct/union/enum definitions, typedefs and
//! `using` aliases.

use super::syntax::{make, visit_children, ClassState, Ctx, ParsedFile};
use crate::item::{ItemKind, Visibility};
use std::cell::Cell;
use tree_sitter::Node;

fn is_record(kind: &str) -> bool {
    matches!(
        kind,
        "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier"
    )
}

/// Dispatches one declaration-like node.
pub(super) fn declaration(node: &Node<'_>, outer: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    match node.kind() {
        "function_definition" => {
            let fd = node
                .child_by_field_name("declarator")
                .and_then(|d| function_declarator(&d));
            if let Some(fd) = fd {
                function(node, &fd, outer, ctx, out);
            }
        }
        "type_definition" => typedef(node, outer, ctx, out),
        "alias_declaration" => {
            if let Some(name) = node.child_by_field_name("name").map(|n| ctx.text(&n)) {
                let vis = ctx.visibility(false);
                out.items.push(make(
                    ItemKind::TypeAlias,
                    name,
                    outer,
                    None,
                    vis,
                    ctx,
                    &[],
                    Vec::new(),
                ));
            }
        }
        kind if is_record(kind) => record(node, outer, ctx, None, out),
        // `declaration` and `field_declaration`.
        _ => {
            if let Some(spec) = node
                .child_by_field_name("type")
                .filter(|t| is_record(t.kind()))
            {
                record(&spec, outer, ctx, None, out);
            }
            let mut cursor = node.walk();
            let declarators: Vec<Node<'_>> = node
                .children_by_field_name("declarator", &mut cursor)
                .collect();
            for d in declarators {
                if let Some(fd) = function_declarator(&d) {
                    function(node, &fd, outer, ctx, out);
                }
            }
        }
    }
}

/// The `function_declarator` a declarator is or wraps (through pointers and references).
fn function_declarator<'t>(d: &Node<'t>) -> Option<Node<'t>> {
    match d.kind() {
        "function_declarator" => Some(*d),
        "pointer_declarator"
        | "reference_declarator"
        | "parenthesized_declarator"
        | "attributed_declarator" => {
            let mut cursor = d.walk();
            let found = d
                .named_children(&mut cursor)
                .find_map(|c| function_declarator(&c));
            found
        }
        _ => None,
    }
}

/// Splits `a::b<c::d>::e` into `a`, `b<c::d>`, `e`.
pub(super) fn scope_split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                depth += 1;
                cur.push(c);
            }
            '>' => {
                depth = depth.saturating_sub(1);
                cur.push(c);
            }
            ':' if depth == 0 && chars.peek() == Some(&':') => {
                chars.next();
                if !cur.is_empty() {
                    parts.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts.iter().map(|p| p.trim().to_string()).collect()
}

fn has_static(node: &Node<'_>, ctx: &Ctx<'_>) -> bool {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .any(|c| c.kind() == "storage_class_specifier" && ctx.text(&c) == "static");
    found
}

/// A function or method: a definition when `node` has a compound body, else a declaration.
fn function(node: &Node<'_>, fd: &Node<'_>, outer: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let Some(name_node) = fd.child_by_field_name("declarator") else {
        return;
    };
    if !matches!(
        name_node.kind(),
        "identifier"
            | "field_identifier"
            | "qualified_identifier"
            | "destructor_name"
            | "operator_name"
            | "template_function"
            | "template_method"
            | "operator_cast"
    ) {
        return; // a function-pointer variable, not a function
    }
    let parts = scope_split(&ctx.text(&name_node));
    let Some((name, quals)) = parts.split_last() else {
        return;
    };
    let body = node.child_by_field_name("body").filter(|b| {
        matches!(
            b.kind(),
            "compound_statement" | "try_statement" | "function_try_block"
        )
    });
    let out_of_line_method = quals.last().is_some_and(|q| {
        q.chars().next().is_some_and(char::is_uppercase)
            || name == q
            || name.strip_prefix('~') == Some(q.as_str())
    });
    let kind = if ctx.class.is_some() || out_of_line_method {
        ItemKind::Method
    } else {
        ItemKind::Function
    };
    let vis = ctx.visibility(has_static(node, ctx));
    out.items.push(make(
        kind,
        name.clone(),
        outer,
        body.as_ref(),
        vis,
        ctx,
        quals,
        Vec::new(),
    ));
}

/// The declared name inside a (possibly pointer/function/array) declarator.
fn declarator_name(d: &Node<'_>, ctx: &Ctx<'_>) -> Option<String> {
    let mut n = *d;
    loop {
        if matches!(
            n.kind(),
            "type_identifier" | "identifier" | "field_identifier"
        ) {
            return Some(ctx.text(&n));
        }
        n = match n.child_by_field_name("declarator") {
            Some(next) => next,
            None => {
                let mut cursor = n.walk();
                let next = n
                    .named_children(&mut cursor)
                    .find(|c| !matches!(c.kind(), "parameter_list" | "comment"))?;
                next
            }
        };
    }
}

fn typedef(node: &Node<'_>, outer: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let mut cursor = node.walk();
    let names: Vec<String> = node
        .children_by_field_name("declarator", &mut cursor)
        .filter_map(|d| declarator_name(&d, ctx))
        .collect();
    if let Some(spec) = node
        .child_by_field_name("type")
        .filter(|t| is_record(t.kind()))
    {
        // `typedef struct { … } T;`: the anonymous struct is named by its typedef.
        record(&spec, outer, ctx, names.first().cloned(), out);
    }
    for name in names {
        let vis = ctx.visibility(false);
        out.items.push(make(
            ItemKind::TypeAlias,
            name,
            outer,
            None,
            vis,
            ctx,
            &[],
            Vec::new(),
        ));
    }
}

/// A class, struct, union or enum with a body. Forward declarations are not items.
fn record(
    spec: &Node<'_>,
    outer: &Node<'_>,
    ctx: &Ctx<'_>,
    fallback_name: Option<String>,
    out: &mut ParsedFile,
) {
    let Some(body) = spec.child_by_field_name("body") else {
        return;
    };
    let kind = match spec.kind() {
        "class_specifier" => ItemKind::Class,
        "struct_specifier" => ItemKind::Struct,
        "union_specifier" => ItemKind::Union,
        _ => ItemKind::Enum,
    };
    let Some(name) = spec
        .child_by_field_name("name")
        .map(|n| ctx.text(&n))
        .or(fallback_name)
    else {
        return;
    };
    let vis = ctx.visibility(false);
    let mut cursor = spec.walk();
    let bases: Vec<String> = spec
        .children(&mut cursor)
        .filter(|c| c.kind() == "base_class_clause")
        .flat_map(|clause| {
            let mut cc = clause.walk();
            clause
                .named_children(&mut cc)
                .filter(|n| !matches!(n.kind(), "access_specifier" | "comment"))
                .map(|n| ctx.text(&n))
                .collect::<Vec<_>>()
        })
        .collect();
    out.items.push(make(
        kind,
        name.clone(),
        outer,
        Some(&body),
        vis,
        ctx,
        &[],
        bases,
    ));
    if kind != ItemKind::Enum {
        let default_access = if kind == ItemKind::Class {
            Visibility::Private
        } else {
            Visibility::Public
        };
        let state = ClassState {
            access: Cell::new(default_access),
            owner: vis,
        };
        let inner = ctx.inside(&scope_split(&name), false, Some(state));
        visit_children(&body, &inner, out);
    }
}

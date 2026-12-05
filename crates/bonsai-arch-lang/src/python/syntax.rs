//! Python syntax facts from one file, via tree-sitter-python.
//!
//! Items are the module-level functions, classes, `ALL_CAPS` constants and imports (found
//! through `if`/`try`/`with`/loop blocks too, since `try: import x` and `if TYPE_CHECKING:`
//! are common), plus the methods and nested classes of every class. Functions nested inside
//! functions are not items. For items inside a class, [`Item::inline_modules`] holds the
//! enclosing class names, outermost first.

use super::imports::{self, ImportStmt};
use crate::item::{DocState, Item, ItemKind, Span, Visibility};
use tree_sitter::{Node, Parser};

/// Everything Bonsai reads from one `.py` file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedFile {
    /// Functions, methods, classes, constants and imports.
    pub items: Vec<Item>,
    /// Every import statement at any nesting depth, in source order.
    pub imports: Vec<ImportStmt>,
    /// The module starts with a docstring.
    pub inner_doc: bool,
    /// The names listed in the module's `__all__`, when it has one.
    pub all_names: Option<Vec<String>>,
    /// The file has a top-level `if __name__ == "__main__":` block: it is run as a script.
    pub has_main_guard: bool,
    /// tree-sitter could not parse part of the file; facts from it are best-effort.
    pub has_errors: bool,
    /// Names used after a dot (`x.name`) or imported by name (`from m import name`) anywhere in
    /// the file: the uses scip-python may not resolve (an untyped receiver, `super()`, a module
    /// found through `sys.path`).
    pub used_names: std::collections::BTreeSet<String>,
}

/// Parses `text`. `file_in_test` marks every item as test code (a file in a test role).
pub fn parse(text: &str, file_in_test: bool) -> ParsedFile {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .expect("tree-sitter-python matches the tree-sitter version");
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
        inner_doc: docstring(&root).is_some(),
        all_names: all_names(&root, src),
        has_main_guard: main_guard(&root, src),
        has_errors: root.has_error(),
        ..ParsedFile::default()
    };
    let ctx = Ctx {
        src,
        container: Vec::new(),
        in_test: file_in_test,
        all: out.all_names.clone(),
    };
    visit_block(&root, &ctx, &mut out);
    out.used_names = used_names(&root, src);
    out
}

/// See [`ParsedFile::used_names`].
fn used_names(root: &Node<'_>, src: &[u8]) -> std::collections::BTreeSet<String> {
    let mut names = std::collections::BTreeSet::new();
    let mut add = |n: Node<'_>| {
        if let Ok(t) = n.utf8_text(src) {
            names.insert(t.to_string());
        }
    };
    let mut stack = vec![*root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "attribute" => {
                if let Some(a) = node.child_by_field_name("attribute") {
                    add(a);
                }
            }
            "import_from_statement" => {
                let mut cursor = node.walk();
                for name in node.children_by_field_name("name", &mut cursor) {
                    let name = name.child_by_field_name("name").unwrap_or(name);
                    let mut inner = name.walk();
                    for part in name
                        .children(&mut inner)
                        .filter(|c| c.kind() == "identifier")
                    {
                        add(part);
                    }
                    if name.kind() == "identifier" {
                        add(name);
                    }
                }
            }
            _ => {}
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    names
}

struct Ctx<'a> {
    src: &'a [u8],
    /// Enclosing class names, outermost first; empty at module level.
    container: Vec<String>,
    in_test: bool,
    /// Module `__all__`, consulted for module-level names only.
    all: Option<Vec<String>>,
}

impl Ctx<'_> {
    fn text(&self, node: &Node<'_>) -> String {
        node.utf8_text(self.src).unwrap_or_default().to_string()
    }

    fn visibility(&self, name: &str) -> Visibility {
        if let (true, Some(all)) = (self.container.is_empty(), &self.all) {
            return if all.iter().any(|n| n == name) {
                Visibility::Public
            } else {
                Visibility::Private
            };
        }
        let dunder = name.len() > 4 && name.starts_with("__") && name.ends_with("__");
        if dunder || !name.starts_with('_') {
            Visibility::Public
        } else {
            Visibility::Private
        }
    }
}

fn visit_block(block: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let mut cursor = block.walk();
    let children: Vec<Node<'_>> = block.named_children(&mut cursor).collect();
    for (i, node) in children.iter().enumerate() {
        match node.kind() {
            "function_definition" | "class_definition" => definition(node, &[], ctx, out),
            "decorated_definition" => {
                let mut c = node.walk();
                let decorators: Vec<String> = node
                    .named_children(&mut c)
                    .filter(|d| d.kind() == "decorator")
                    .map(|d| ctx.text(&d))
                    .collect();
                if let Some(def) = node.child_by_field_name("definition") {
                    definition(&def, &decorators, ctx, out);
                }
            }
            "expression_statement" => {
                let next = children[i + 1..].iter().find(|n| n.kind() != "comment");
                constant(node, next, ctx, out);
            }
            "import_statement" | "import_from_statement" if ctx.container.is_empty() => {
                import_item(node, ctx, out);
            }
            "if_statement" | "try_statement" | "with_statement" | "for_statement"
            | "while_statement" | "match_statement" => descend(node, ctx, out),
            _ => {}
        }
    }
}

/// Visits the blocks of a compound statement and of its `elif`/`else`/`except`/`finally`
/// clauses.
fn descend(node: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "block" => visit_block(&child, ctx, out),
            "elif_clause"
            | "else_clause"
            | "except_clause"
            | "except_group_clause"
            | "finally_clause"
            | "case_clause" => descend(&child, ctx, out),
            _ => {}
        }
    }
}

fn definition(node: &Node<'_>, decorators: &[String], ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let is_class = node.kind() == "class_definition";
    let Some(name) = node.child_by_field_name("name").map(|n| ctx.text(&n)) else {
        return;
    };
    let body = node.child_by_field_name("body");
    let bases = if is_class {
        class_bases(node, ctx)
    } else {
        Vec::new()
    };
    let in_test = ctx.in_test
        || if is_class {
            name.starts_with("Test") || bases.iter().any(|b| b.ends_with("TestCase"))
        } else {
            name == "test" || name.starts_with("test_")
        };
    let kind = match (is_class, ctx.container.is_empty()) {
        (true, _) => ItemKind::Class,
        (false, true) => ItemKind::Function,
        (false, false) => ItemKind::Method,
    };
    out.items.push(Item {
        kind,
        name: name.clone(),
        inline_modules: ctx.container.clone(),
        span: Span::of(node),
        body: body.as_ref().map(Span::of),
        visibility: ctx.visibility(&name),
        doc: doc_state(body.as_ref()),
        in_test,
        attrs: decorators.to_vec(),
        string_refs: Vec::new(),
        trait_name: None,
        bases,
    });
    if let (true, Some(body)) = (is_class, body) {
        let mut container = ctx.container.clone();
        container.push(name);
        let inner = Ctx {
            src: ctx.src,
            container,
            in_test,
            all: None,
        };
        visit_block(&body, &inner, out);
    }
}

fn class_bases(node: &Node<'_>, ctx: &Ctx<'_>) -> Vec<String> {
    let Some(list) = node.child_by_field_name("superclasses") else {
        return Vec::new();
    };
    let mut cursor = list.walk();
    list.named_children(&mut cursor)
        .filter(|c| {
            !matches!(
                c.kind(),
                "keyword_argument" | "comment" | "dictionary_splat"
            )
        })
        .map(|c| ctx.text(&c))
        .collect()
}

fn import_item(node: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let name = if node.kind() == "import_statement" {
        let mut cursor = node.walk();
        let names: Vec<String> = node
            .children_by_field_name("name", &mut cursor)
            .map(|n| ctx.text(&n))
            .collect();
        names.join(", ")
    } else {
        node.child_by_field_name("module_name")
            .map(|m| ctx.text(&m))
            .unwrap_or_default()
    };
    out.items.push(Item {
        kind: ItemKind::Use,
        name,
        inline_modules: Vec::new(),
        span: Span::of(node),
        body: None,
        // An import binds a name but is not part of the module's own interface.
        visibility: Visibility::Private,
        doc: DocState::Missing,
        in_test: ctx.in_test,
        attrs: Vec::new(),
        string_refs: Vec::new(),
        trait_name: None,
        bases: Vec::new(),
    });
}

/// `NAME = …` / `NAME: T = …` at module level with an ALL_CAPS name.
fn constant(stmt: &Node<'_>, next: Option<&Node<'_>>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    if !ctx.container.is_empty() {
        return;
    }
    let Some(assign) = stmt.named_child(0).filter(|n| n.kind() == "assignment") else {
        return;
    };
    let Some(left) = assign
        .child_by_field_name("left")
        .filter(|l| l.kind() == "identifier")
    else {
        return;
    };
    let name = ctx.text(&left);
    if !is_constant_name(&name) {
        return;
    }
    // An attribute docstring: a bare string on the line after the assignment.
    let doc = if next.is_some_and(is_string_statement) {
        DocState::Outer
    } else {
        DocState::Missing
    };
    out.items.push(Item {
        kind: ItemKind::Const,
        name: name.clone(),
        inline_modules: Vec::new(),
        span: Span::of(stmt),
        body: None,
        visibility: ctx.visibility(&name),
        doc,
        in_test: ctx.in_test,
        attrs: Vec::new(),
        string_refs: Vec::new(),
        trait_name: None,
        bases: Vec::new(),
    });
}

fn is_constant_name(name: &str) -> bool {
    let core = name.trim_start_matches('_');
    core.chars().any(|c| c.is_ascii_uppercase())
        && core
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn is_string_statement(node: &Node<'_>) -> bool {
    node.kind() == "expression_statement"
        && node
            .named_child(0)
            .is_some_and(|s| matches!(s.kind(), "string" | "concatenated_string"))
}

/// The leading docstring statement of a module or a `block`, if any.
fn docstring<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let first = node
        .named_children(&mut cursor)
        .find(|n| n.kind() != "comment")?;
    is_string_statement(&first).then_some(first)
}

fn doc_state(body: Option<&Node<'_>>) -> DocState {
    if body.and_then(docstring).is_some() {
        DocState::Outer
    } else {
        DocState::Missing
    }
}

/// `if __name__ == "__main__":` among the module's own statements.
fn main_guard(root: &Node<'_>, src: &[u8]) -> bool {
    let mut cursor = root.walk();
    let found = root.named_children(&mut cursor).any(|n| {
        n.kind() == "if_statement"
            && n.child_by_field_name("condition").is_some_and(|c| {
                c.kind() == "comparison_operator" && {
                    let t = c.utf8_text(src).unwrap_or_default();
                    t.contains("__name__") && t.contains("__main__")
                }
            })
    });
    found
}

/// The module's `__all__`: `= [...]`, `= (...)`, `+= [...]`, `.extend([...])`, `.append("x")`.
fn all_names(root: &Node<'_>, src: &[u8]) -> Option<Vec<String>> {
    let mut names: Option<Vec<String>> = None;
    let mut cursor = root.walk();
    for stmt in root.named_children(&mut cursor) {
        if stmt.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = stmt.named_child(0) else {
            continue;
        };
        let value = match expr.kind() {
            "assignment" | "augmented_assignment"
                if expr
                    .child_by_field_name("left")
                    .is_some_and(|l| l.utf8_text(src) == Ok("__all__")) =>
            {
                expr.child_by_field_name("right")
            }
            "call"
                if expr.child_by_field_name("function").is_some_and(|f| {
                    matches!(
                        f.utf8_text(src),
                        Ok("__all__.extend") | Ok("__all__.append")
                    )
                }) =>
            {
                expr.child_by_field_name("arguments")
            }
            _ => None,
        };
        if let Some(value) = value {
            let list = names.get_or_insert_with(Vec::new);
            // A plain `=` restarts the list; `+=` and calls extend it.
            if expr.kind() == "assignment" {
                list.clear();
            }
            strings(&value, src, list);
        }
    }
    names
}

fn strings(node: &Node<'_>, src: &[u8], out: &mut Vec<String>) {
    match node.kind() {
        "string" => {
            let mut cursor = node.walk();
            let content: String = node
                .named_children(&mut cursor)
                .filter(|c| c.kind() == "string_content")
                .filter_map(|c| c.utf8_text(src).ok())
                .collect();
            out.push(content);
        }
        "list" | "tuple" | "binary_operator" | "parenthesized_expression" | "argument_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                strings(&child, src, out);
            }
        }
        _ => {}
    }
}

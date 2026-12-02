//! Import statements, read from the syntax tree (`import a.b as c`, `from ..x import y`).

use tree_sitter::Node;

/// One name brought in by a `from … import` statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedName {
    /// The name as exported by the module.
    pub name: String,
    /// The `as` binding, if any.
    pub alias: Option<String>,
}

/// The shape of an import statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportKind {
    /// `import a.b.c` or `import a.b as x` (one value per imported module).
    Import {
        /// The dotted module path.
        module: String,
        /// The `as` binding, if any.
        alias: Option<String>,
    },
    /// `from [.…]module import names` (or `*`).
    From {
        /// Number of leading dots; 0 for an absolute import.
        level: u32,
        /// The dotted module path after the dots; empty for `from . import x`.
        module: String,
        /// The imported names, empty for a star import.
        names: Vec<ImportedName>,
        /// `from module import *`.
        star: bool,
    },
}

/// One import, with where it sits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportStmt {
    /// 1-based line of the statement.
    pub line: u32,
    /// What is imported.
    pub kind: ImportKind,
    /// Inside a `try`, a function body, or an `if TYPE_CHECKING:` block: the import is
    /// optional, lazy or type-only, so a failure to resolve it is less alarming.
    pub guarded: bool,
}

impl ImportStmt {
    /// The import as written, for reports: `a.b`, `..x`, `.`.
    pub fn spec(&self) -> String {
        match &self.kind {
            ImportKind::Import { module, .. } => module.clone(),
            ImportKind::From { level, module, .. } => {
                format!("{}{module}", ".".repeat(*level as usize))
            }
        }
    }
}

/// Every import statement in the tree, in source order, at any nesting depth.
pub(super) fn collect(root: &Node<'_>, src: &[u8]) -> Vec<ImportStmt> {
    let mut out = Vec::new();
    // Explicit stack: generated code can nest deeply and parser threads have small stacks.
    let mut stack = vec![(*root, false)];
    while let Some((node, guarded)) = stack.pop() {
        match node.kind() {
            "import_statement" => import(&node, src, guarded, &mut out),
            "import_from_statement" => from(&node, src, guarded, &mut out),
            kind => {
                let inner = guarded
                    || matches!(kind, "try_statement" | "function_definition")
                    || (kind == "if_statement" && type_checking(&node, src));
                let mut cursor = node.walk();
                let children: Vec<_> = node.named_children(&mut cursor).collect();
                // Reverse so the stack pops in source order.
                stack.extend(children.into_iter().rev().map(|c| (c, inner)));
            }
        }
    }
    out
}

fn text(node: &Node<'_>, src: &[u8]) -> String {
    node.utf8_text(src).unwrap_or_default().to_string()
}

fn type_checking(node: &Node<'_>, src: &[u8]) -> bool {
    node.child_by_field_name("condition")
        .is_some_and(|c| text(&c, src).contains("TYPE_CHECKING"))
}

fn import(node: &Node<'_>, src: &[u8], guarded: bool, out: &mut Vec<ImportStmt>) {
    let mut cursor = node.walk();
    for child in node.children_by_field_name("name", &mut cursor) {
        let (module, alias) = name_and_alias(&child, src);
        out.push(ImportStmt {
            line: node.start_position().row as u32 + 1,
            kind: ImportKind::Import { module, alias },
            guarded,
        });
    }
}

fn from(node: &Node<'_>, src: &[u8], guarded: bool, out: &mut Vec<ImportStmt>) {
    let (level, module) = match node.child_by_field_name("module_name") {
        Some(m) if m.kind() == "relative_import" => {
            let mut level = 0;
            let mut module = String::new();
            let mut cursor = m.walk();
            for part in m.named_children(&mut cursor) {
                match part.kind() {
                    "import_prefix" => level = text(&part, src).matches('.').count() as u32,
                    "dotted_name" => module = text(&part, src),
                    _ => {}
                }
            }
            (level, module)
        }
        Some(m) => (0, text(&m, src)),
        None => return,
    };
    let mut cursor = node.walk();
    let names: Vec<ImportedName> = node
        .children_by_field_name("name", &mut cursor)
        .map(|n| {
            let (name, alias) = name_and_alias(&n, src);
            ImportedName { name, alias }
        })
        .collect();
    let mut cursor = node.walk();
    let star = node
        .named_children(&mut cursor)
        .any(|c| c.kind() == "wildcard_import");
    out.push(ImportStmt {
        line: node.start_position().row as u32 + 1,
        kind: ImportKind::From {
            level,
            module,
            names,
            star,
        },
        guarded,
    });
}

/// `a.b` or `a.b as c`.
fn name_and_alias(node: &Node<'_>, src: &[u8]) -> (String, Option<String>) {
    if node.kind() == "aliased_import" {
        let name = node
            .child_by_field_name("name")
            .map(|n| text(&n, src))
            .unwrap_or_default();
        let alias = node.child_by_field_name("alias").map(|a| text(&a, src));
        (name, alias)
    } else {
        (text(node, src), None)
    }
}

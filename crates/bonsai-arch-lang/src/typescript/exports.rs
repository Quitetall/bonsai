//! What a file exports without a declaration saying so, and its file-level doc comment.

use std::collections::HashSet;
use tree_sitter::Node;

/// Whether the file opens with a file-level doc comment.
pub(super) fn file_doc(root: &Node<'_>, src: &[u8]) -> bool {
    let mut cursor = root.walk();
    let mut kids = root.named_children(&mut cursor);
    let Some(first) = kids.next().filter(|c| c.kind() == "comment") else {
        return false;
    };
    let text = first.utf8_text(src).unwrap_or_default();
    if !text.starts_with("/**") {
        return false;
    }
    let tagged = ["@fileoverview", "@file", "@module", "@packageDocumentation"]
        .iter()
        .any(|t| text.contains(t));
    let detached = kids
        .next()
        .is_none_or(|n| n.start_position().row > first.end_position().row + 1);
    tagged || detached
}

/// Names a file exports without declaring them in an `export` statement.
pub(super) fn exported_names(root: &Node<'_>, src: &[u8]) -> HashSet<String> {
    let mut names = HashSet::new();
    let text = |n: &Node<'_>| n.utf8_text(src).unwrap_or_default().to_string();
    let mut cursor = root.walk();
    for stmt in root.named_children(&mut cursor) {
        match stmt.kind() {
            "export_statement" if stmt.child_by_field_name("source").is_none() => {
                if let Some(v) = stmt
                    .child_by_field_name("value")
                    .filter(|v| v.kind() == "identifier")
                {
                    names.insert(text(&v));
                }
                let mut c = stmt.walk();
                for clause in stmt
                    .named_children(&mut c)
                    .filter(|n| n.kind() == "export_clause")
                {
                    let mut cc = clause.walk();
                    for spec in clause.named_children(&mut cc) {
                        if let Some(n) = spec.child_by_field_name("name") {
                            names.insert(text(&n));
                        }
                    }
                }
            }
            "expression_statement" => commonjs_exports(&stmt, src, &mut names),
            _ => {}
        }
    }
    names
}

/// `module.exports = { a, b }`, `module.exports = a`, `exports.a = …`, `module.exports.a = …`.
fn commonjs_exports(stmt: &Node<'_>, src: &[u8], names: &mut HashSet<String>) {
    let text = |n: &Node<'_>| n.utf8_text(src).unwrap_or_default().to_string();
    let Some(assign) = stmt
        .named_child(0)
        .filter(|n| n.kind() == "assignment_expression")
    else {
        return;
    };
    let (Some(left), Some(right)) = (
        assign.child_by_field_name("left"),
        assign.child_by_field_name("right"),
    ) else {
        return;
    };
    let left_text = text(&left);
    if left_text == "module.exports" {
        match right.kind() {
            "identifier" => {
                names.insert(text(&right));
            }
            "object" => {
                let mut c = right.walk();
                for prop in right.named_children(&mut c) {
                    match prop.kind() {
                        "shorthand_property_identifier" => {
                            names.insert(text(&prop));
                        }
                        "pair" => {
                            if let Some(v) = prop
                                .child_by_field_name("value")
                                .filter(|v| v.kind() == "identifier")
                            {
                                names.insert(text(&v));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    } else if let Some(name) = left_text
        .strip_prefix("module.exports.")
        .or_else(|| left_text.strip_prefix("exports."))
    {
        if right.kind() == "identifier" {
            names.insert(text(&right));
        } else {
            names.insert(name.to_string());
        }
    }
}

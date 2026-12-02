//! The Python rewriter: every import of the moved module, in the files that import it and in
//! the moved file's own relative imports, respelled for the new location. Imports are found
//! through the model's resolved import edges (file and line), then read from syntax.

use super::{EditSet, TextEdit};
use crate::error::RefactorError;
use crate::plan::{Plan, PythonMove};
use bonsai_arch_model::RepoModel;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Node, Parser};

fn parse(text: &str) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .ok()?;
    parser.parse(text, None)
}

fn src<'a>(text: &'a str, n: Node<'_>) -> &'a str {
    &text[n.start_byte()..n.end_byte()]
}

fn parts(dotted: &str) -> Vec<String> {
    dotted
        .split('.')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `target` as seen from a module in package `pkg`, relative: `.x`, `..b.y`.
fn render_relative(pkg: &[String], target: &[String]) -> String {
    let common = pkg.iter().zip(target).take_while(|(a, b)| a == b).count();
    format!(
        "{}{}",
        ".".repeat(pkg.len() - common + 1),
        target[common..].join(".")
    )
}

fn render(pkg: &[String], target: &[String], relative: bool) -> String {
    if relative {
        render_relative(pkg, target)
    } else {
        target.join(".")
    }
}

/// The package a file's relative imports resolve against.
fn package_of(module: &[String], file: &str) -> Vec<String> {
    let init = file.ends_with("/__init__.py") || file == "__init__.py";
    let n = if init {
        module.len()
    } else {
        module.len().saturating_sub(1)
    };
    module[..n].to_vec()
}

struct FromStmt<'t> {
    node: Node<'t>,
    module_node: Node<'t>,
    level: usize,
    module: Vec<String>,
    names: Vec<Node<'t>>,
    star: bool,
}

fn from_stmt<'t>(text: &str, node: Node<'t>) -> Option<FromStmt<'t>> {
    let module_node = node.child_by_field_name("module_name")?;
    let written = src(text, module_node);
    let level = written.chars().take_while(|c| *c == '.').count();
    let module = parts(&written[level..]);
    let mut cursor = node.walk();
    let names = node.children_by_field_name("name", &mut cursor).collect();
    let mut cursor = node.walk();
    let star = node
        .named_children(&mut cursor)
        .any(|c| c.kind() == "wildcard_import");
    Some(FromStmt {
        node,
        module_node,
        level,
        module,
        names,
        star,
    })
}

/// The dotted-name node of an import name (`a.b` or `a.b as c`) and its alias, if any.
fn name_parts<'t>(n: Node<'t>) -> (Node<'t>, Option<Node<'t>>) {
    if n.kind() == "aliased_import" {
        (
            n.child_by_field_name("name").unwrap_or(n),
            n.child_by_field_name("alias"),
        )
    } else {
        (n, None)
    }
}

fn statements<'t>(root: Node<'t>) -> BTreeMap<u32, Vec<Node<'t>>> {
    let mut by_line: BTreeMap<u32, Vec<Node<'t>>> = BTreeMap::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if matches!(n.kind(), "import_statement" | "import_from_statement") {
            by_line
                .entry(n.start_position().row as u32 + 1)
                .or_default()
                .push(n);
            continue;
        }
        let mut cursor = n.walk();
        stack.extend(n.named_children(&mut cursor));
    }
    by_line
}

fn indent_of(text: &str, node: Node<'_>) -> String {
    let line = text[..node.start_byte()].rfind('\n').map_or(0, |i| i + 1);
    text[line..node.start_byte()]
        .chars()
        .take_while(|c| c.is_whitespace())
        .collect()
}

/// Respells the import statements of an importer (not the moved file).
fn importer(
    text: &str,
    file: &str,
    lines: &BTreeSet<u32>,
    pkg: &[String],
    pm: &PythonMove,
    out: &mut Vec<TextEdit>,
) {
    let Some(tree) = parse(text) else { return };
    let by_line = statements(tree.root_node());
    let old_dotted = pm.old_module.join(".");
    let _ = file;
    let mut rewrite_attrs = false;
    for line in lines {
        for node in by_line.get(line).into_iter().flatten() {
            if node.kind() == "import_statement" {
                let mut cursor = node.walk();
                for name in node.children_by_field_name("name", &mut cursor) {
                    let (dotted, alias) = name_parts(name);
                    if src(text, dotted) == old_dotted {
                        out.push(TextEdit {
                            start: dotted.start_byte(),
                            end: dotted.end_byte(),
                            new_text: pm.new_module.join("."),
                        });
                        rewrite_attrs |= alias.is_none();
                    }
                }
            } else if let Some(stmt) = from_stmt(text, *node) {
                from_statement(text, &stmt, pkg, pm, out);
            }
        }
    }
    if rewrite_attrs {
        attribute_chains(
            text,
            tree.root_node(),
            &old_dotted,
            &pm.new_module.join("."),
            out,
        );
    }
}

fn from_statement(
    text: &str,
    st: &FromStmt<'_>,
    pkg: &[String],
    pm: &PythonMove,
    out: &mut Vec<TextEdit>,
) {
    let relative = st.level > 0;
    let mut base: Vec<String> = if relative {
        if st.level - 1 > pkg.len() {
            return;
        }
        pkg[..pkg.len() - (st.level - 1)].to_vec()
    } else {
        Vec::new()
    };
    base.extend(st.module.iter().cloned());
    if base == pm.old_module {
        out.push(TextEdit {
            start: st.module_node.start_byte(),
            end: st.module_node.end_byte(),
            new_text: render(pkg, &pm.new_module, relative),
        });
        return;
    }
    if st.star || base.len() + 1 != pm.old_module.len() || !pm.old_module.starts_with(&base) {
        return;
    }
    let leaf = &pm.old_module[pm.old_module.len() - 1];
    let Some(hit) = st
        .names
        .iter()
        .position(|n| src(text, name_parts(*n).0) == leaf)
    else {
        return;
    };
    let new_leaf = &pm.new_module[pm.new_module.len() - 1];
    let new_parent = &pm.new_module[..pm.new_module.len() - 1];
    let (dotted, alias) = name_parts(st.names[hit]);
    if new_parent == base.as_slice() {
        out.push(TextEdit {
            start: dotted.start_byte(),
            end: dotted.end_byte(),
            new_text: if alias.is_none() && new_leaf != leaf {
                format!("{new_leaf} as {leaf}")
            } else {
                new_leaf.clone()
            },
        });
        return;
    }
    let bound = alias.map_or_else(
        || (new_leaf != leaf).then(|| leaf.clone()),
        |a| Some(src(text, a).to_string()),
    );
    let tail = bound.map_or(String::new(), |b| format!(" as {b}"));
    let moved_line = if new_parent.is_empty() && !relative {
        format!("import {new_leaf}{tail}")
    } else {
        format!(
            "from {} import {new_leaf}{tail}",
            render(pkg, new_parent, relative)
        )
    };
    let rest: Vec<&str> = st
        .names
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != hit)
        .map(|(_, n)| src(text, *n))
        .collect();
    let mut lines = Vec::new();
    if !rest.is_empty() {
        lines.push(format!(
            "from {} import {}",
            src(text, st.module_node),
            rest.join(", ")
        ));
    }
    lines.push(moved_line);
    out.push(TextEdit {
        start: st.node.start_byte(),
        end: st.node.end_byte(),
        new_text: lines.join(&format!("\n{}", indent_of(text, st.node))),
    });
}

/// `pkg.a.x.f` where `import pkg.a.x` bound the name `pkg`: respell the module prefix.
fn attribute_chains(text: &str, root: Node<'_>, old: &str, new: &str, out: &mut Vec<TextEdit>) {
    fn dotted(text: &str, n: Node<'_>) -> Option<String> {
        match n.kind() {
            "identifier" => Some(src(text, n).to_string()),
            "attribute" => {
                let object = dotted(text, n.child_by_field_name("object")?)?;
                Some(format!(
                    "{object}.{}",
                    src(text, n.child_by_field_name("attribute")?)
                ))
            }
            _ => None,
        }
    }
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.kind() == "import_statement" || n.kind() == "import_from_statement" {
            continue;
        }
        if n.kind() == "attribute" {
            let mut cur = Some(n);
            while let Some(c) = cur.filter(|c| c.kind() == "attribute") {
                if dotted(text, c).as_deref() == Some(old) {
                    out.push(TextEdit {
                        start: c.start_byte(),
                        end: c.end_byte(),
                        new_text: new.to_string(),
                    });
                    break;
                }
                cur = c.child_by_field_name("object");
            }
            continue;
        }
        let mut cursor = n.walk();
        stack.extend(n.named_children(&mut cursor));
    }
}

/// Respells the moved file's own relative imports for its new package.
fn moved_file(text: &str, old_pkg: &[String], new_pkg: &[String], out: &mut Vec<TextEdit>) {
    let Some(tree) = parse(text) else { return };
    for nodes in statements(tree.root_node()).values() {
        for node in nodes.iter().filter(|n| n.kind() == "import_from_statement") {
            let Some(st) = from_stmt(text, *node) else {
                continue;
            };
            if st.level == 0 || st.level - 1 > old_pkg.len() {
                continue;
            }
            let mut target = old_pkg[..old_pkg.len() - (st.level - 1)].to_vec();
            target.extend(st.module.iter().cloned());
            let spelled = render_relative(new_pkg, &target);
            if spelled != src(text, st.module_node) {
                out.push(TextEdit {
                    start: st.module_node.start_byte(),
                    end: st.module_node.end_byte(),
                    new_text: spelled,
                });
            }
        }
    }
}

/// Collects the Python edits of `plan` into `set`.
pub(crate) fn collect(
    model: &RepoModel,
    plan: &Plan,
    set: &mut EditSet,
) -> Result<(), RefactorError> {
    let pm = plan
        .python
        .as_ref()
        .ok_or_else(|| RefactorError::Edit("not a Python plan".to_string()))?;
    let py = model.python();
    let mut importers: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
    for e in &py.imports.edges {
        if e.to == plan.op.from && e.from != plan.op.from {
            importers.entry(e.from.as_str()).or_default().insert(e.line);
        }
    }
    for (file, lines) in importers {
        let Some(f) = py.files.get(file) else {
            continue;
        };
        let pkg = package_of(&f.module.parts, file);
        let mut out = Vec::new();
        importer(&f.text, file, &lines, &pkg, pm, &mut out);
        out.into_iter().for_each(|e| set.push(file, e));
    }
    let own = &py.files[&plan.op.from];
    let old_pkg = package_of(&pm.old_module, &plan.op.from);
    let new_pkg = package_of(&pm.new_module, &plan.op.to);
    let mut out = Vec::new();
    moved_file(&own.text, &old_pkg, &new_pkg, &mut out);
    out.into_iter().for_each(|e| set.push(&plan.op.from, e));
    Ok(())
}

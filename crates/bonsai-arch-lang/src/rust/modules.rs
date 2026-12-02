//! Module resolution: from a target's crate root, follow `mod` declarations to files the way
//! rustc does, including `#[path]`, `mod.rs` and declarations inside inline modules.

use super::syntax::{ModDecl, ParsedFile};
use crate::item::{DocState, Visibility};
use std::collections::BTreeSet;

/// One module of a crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// Path from the crate root (`[]` is the root), e.g. `["net", "p2p"]`.
    pub path: Vec<String>,
    /// The file holding the module's items.
    pub file: String,
    /// Declared with a body (`mod x { … }`) inside `file`.
    pub inline: bool,
    /// Compiled only for tests (`#[cfg(test)]` on it or an ancestor).
    pub in_test: bool,
    pub visibility: Visibility,
    pub doc: DocState,
    /// Where it is declared (file, line); `None` for the crate root.
    pub decl: Option<(String, u32)>,
}

/// A `mod x;` whose file does not exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    pub file: String,
    pub line: u32,
    pub name: String,
    /// The paths that were tried.
    pub tried: Vec<String>,
}

/// The modules of one crate (one build target).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleTree {
    pub modules: Vec<Module>,
    pub unresolved: Vec<Unresolved>,
}

impl ModuleTree {
    /// The file that defines `crate::<path>`.
    pub fn file_of(&self, path: &[&str]) -> Option<&str> {
        self.modules
            .iter()
            .find(|m| m.path.iter().map(String::as_str).eq(path.iter().copied()))
            .map(|m| m.file.as_str())
    }

    /// Every file in the crate.
    pub fn files(&self) -> BTreeSet<&str> {
        self.modules.iter().map(|m| m.file.as_str()).collect()
    }
}

/// Resolves the module tree rooted at `root_file`. `files` is the repository file list;
/// `parsed` yields a file's syntax facts.
pub fn resolve(
    root_file: &str,
    root_in_test: bool,
    files: &BTreeSet<String>,
    parsed: &mut dyn FnMut(&str) -> Option<std::sync::Arc<ParsedFile>>,
) -> ModuleTree {
    let mut tree = ModuleTree::default();
    let mut seen = BTreeSet::new();
    let mut stack = vec![Pending {
        file: root_file.to_string(),
        path: Vec::new(),
        in_test: root_in_test,
        owns_dir: true,
        visibility: Visibility::Public,
        decl_doc: DocState::Missing,
        decl: None,
    }];
    while let Some(p) = stack.pop() {
        if !seen.insert(p.file.clone()) {
            continue;
        }
        let Some(file) = parsed(&p.file) else {
            continue;
        };
        tree.modules.push(Module {
            path: p.path.clone(),
            file: p.file.clone(),
            inline: false,
            in_test: p.in_test,
            visibility: p.visibility,
            doc: if p.decl_doc.is_documented() {
                p.decl_doc
            } else if file.inner_doc {
                DocState::Inner
            } else {
                DocState::Missing
            },
            decl: p.decl.clone(),
        });
        // A declaration inside a `#[cfg(test)]` inline module is already marked in_test by
        // the syntax pass.
        for d in &file.mod_decls {
            let mut path = p.path.clone();
            path.extend(d.inline_modules.iter().cloned());
            path.push(d.name.clone());
            let in_test = p.in_test || d.in_test;
            if d.inline {
                tree.modules.push(Module {
                    path,
                    file: p.file.clone(),
                    inline: true,
                    in_test,
                    visibility: d.visibility,
                    doc: d.doc,
                    decl: Some((p.file.clone(), d.line)),
                });
                continue;
            }
            let tried = candidates(&p.file, p.owns_dir, d);
            match tried.iter().find(|c| files.contains(*c)) {
                Some(found) => stack.push(Pending {
                    file: found.clone(),
                    path,
                    in_test,
                    // A file reached through `#[path]` owns its directory, like `mod.rs`.
                    owns_dir: d.path_attr.is_some() || found.ends_with("/mod.rs"),
                    visibility: d.visibility,
                    decl_doc: d.doc,
                    decl: Some((p.file.clone(), d.line)),
                }),
                None => tree.unresolved.push(Unresolved {
                    file: p.file.clone(),
                    line: d.line,
                    name: d.name.clone(),
                    tried,
                }),
            }
        }
    }
    tree.modules.sort_by(|a, b| a.path.cmp(&b.path));
    tree
}

struct Pending {
    file: String,
    path: Vec<String>,
    in_test: bool,
    /// Child modules live in this file's directory (crate roots, `mod.rs`, `#[path]`
    /// files) rather than in a directory named after the file.
    owns_dir: bool,
    visibility: Visibility,
    decl_doc: DocState,
    decl: Option<(String, u32)>,
}

/// Where `mod name;` declared in `file` may live, in rustc's order.
fn candidates(file: &str, owns_dir: bool, d: &ModDecl) -> Vec<String> {
    let dir = parent(file);
    let module_dir = if owns_dir {
        dir.to_string()
    } else {
        join(dir, stem(file))
    };
    if let Some(path) = &d.path_attr {
        // Outside inline modules a `#[path]` is relative to the declaring file's directory;
        // inside them, to the inline modules' directory.
        let base = if d.inline_modules.is_empty() {
            dir.to_string()
        } else {
            d.inline_modules
                .iter()
                .fold(module_dir, |acc, m| join(&acc, m))
        };
        return vec![normalize(&join(&base, path))];
    }
    let base = d
        .inline_modules
        .iter()
        .fold(module_dir, |acc, m| join(&acc, m));
    vec![
        normalize(&join(&base, &format!("{}.rs", d.name))),
        normalize(&join(&base, &format!("{}/mod.rs", d.name))),
    ]
}

fn parent(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn stem(file: &str) -> &str {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.strip_suffix(".rs").unwrap_or(name)
}

fn join(dir: &str, rel: &str) -> String {
    if dir.is_empty() {
        rel.to_string()
    } else {
        format!("{dir}/{rel}")
    }
}

/// Resolves `.` and `..` segments.
fn normalize(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust::syntax::parse;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn tree(files: &[(&str, &str)], root: &str) -> ModuleTree {
        let set: BTreeSet<String> = files.iter().map(|(p, _)| p.to_string()).collect();
        let map: BTreeMap<String, String> = files
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect();
        resolve(root, false, &set, &mut |p| {
            map.get(p).map(|t| Arc::new(parse(t, false)))
        })
    }

    #[test]
    fn mod_rs_and_non_mod_rs_layouts() {
        let t = tree(
            &[
                ("src/lib.rs", "pub mod a;\npub mod b;\n"),
                ("src/a.rs", "pub mod inner;\n"),
                ("src/a/inner.rs", ""),
                ("src/b/mod.rs", "mod c;\n"),
                ("src/b/c.rs", ""),
            ],
            "src/lib.rs",
        );
        assert_eq!(t.file_of(&["a", "inner"]), Some("src/a/inner.rs"));
        assert_eq!(t.file_of(&["b"]), Some("src/b/mod.rs"));
        assert_eq!(t.file_of(&["b", "c"]), Some("src/b/c.rs"));
        assert!(t.unresolved.is_empty());
    }

    #[test]
    fn path_attribute_is_followed() {
        // BLUT #10: `#[path = "x_tests.rs"] mod tests;` wires the file in.
        let t = tree(
            &[
                ("src/lib.rs", "pub mod x;\n"),
                (
                    "src/x.rs",
                    "#[cfg(test)]\n#[path = \"x_tests.rs\"]\nmod tests;\n",
                ),
                ("src/x_tests.rs", "#[test] fn t() {}\n"),
            ],
            "src/lib.rs",
        );
        let m = t
            .modules
            .iter()
            .find(|m| m.file == "src/x_tests.rs")
            .unwrap();
        assert_eq!(m.path, ["x", "tests"]);
        assert!(m.in_test);
    }

    #[test]
    fn declarations_inside_inline_modules() {
        let t = tree(
            &[
                ("src/lib.rs", "mod outer {\n    pub mod leaf;\n}\n"),
                ("src/outer/leaf.rs", ""),
            ],
            "src/lib.rs",
        );
        assert_eq!(t.file_of(&["outer", "leaf"]), Some("src/outer/leaf.rs"));
        assert!(t.modules.iter().any(|m| m.inline && m.path == ["outer"]));
    }

    #[test]
    fn missing_files_are_reported_not_guessed() {
        let t = tree(&[("src/main.rs", "mod gone;\n")], "src/main.rs");
        assert_eq!(t.unresolved.len(), 1);
        assert_eq!(t.unresolved[0].tried, ["src/gone.rs", "src/gone/mod.rs"]);
    }

    #[test]
    fn module_docs_come_from_the_declaration_or_the_file() {
        let t = tree(
            &[
                (
                    "src/lib.rs",
                    "/// Outer.\npub mod a;\npub mod b;\npub mod c;\n",
                ),
                ("src/a.rs", ""),
                ("src/b.rs", "#![forbid(unsafe_code)]\n//! Inner.\n"),
                ("src/c.rs", "pub fn x() {}\n"),
            ],
            "src/lib.rs",
        );
        let doc = |name: &str| t.modules.iter().find(|m| m.path == [name]).unwrap().doc;
        assert_eq!(doc("a"), DocState::Outer);
        assert_eq!(doc("b"), DocState::Inner);
        assert_eq!(doc("c"), DocState::Missing);
    }
}

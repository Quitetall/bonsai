//! The TypeScript/JavaScript move: its preconditions, and the respelling of every module
//! specifier that names the moved file, computed and proven while planning.
//!
//! The proof: every module reference of the repository is resolved twice with the adapter's
//! own resolver, over the file list before the move and over the file list after it with the
//! respelled specifiers. A reference that named the moved file must name the destination, and
//! every other reference must name what it named before. Anything else is a refusal, so a plan
//! that exists is one whose references all still resolve.
//!
//! References read: every import form the adapter reads (static, `import type`, side-effect,
//! `export … from`, `import x = require()`, `import()`, `require()`, `typeof import()`), plus
//! three that are not imports: the first argument of a module-path call (`jest.mock`,
//! `vi.mock`, `require.resolve`, `import.meta.resolve`, …, and `import()`/`require()` with a
//! template literal), an ambient `declare module './x'`, and `/// <reference path>`. Any other
//! string literal that names the moved file by a relative path is refused: Bonsai cannot tell
//! whether it is a module path.

use crate::edits::{apply_edits, TextEdit, WorkspaceEdit};
use crate::error::{Precondition, ScriptRef};
use crate::plan::{check_dest_role, ext, non_source_dir, parent, stem, Language, MoveOp, Plan};
use bonsai_arch_lang::typescript::imports::ImportStmt;
use bonsai_arch_lang::typescript::modules::{Index, Resolver, UnresolvedKind};
use bonsai_arch_lang::typescript::packages::{join_path, owner, TsPackage};
use bonsai_arch_lang::typescript::syntax::{self, Dialect};
use bonsai_arch_lang::typescript::tsconfig::TsConfig;
use bonsai_arch_lang::typescript::{skipped, TypeScriptProject};
use bonsai_arch_lang::FileRole;
use bonsai_arch_model::RepoModel;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use tree_sitter::{Node, Parser};

/// Extensions of the files a TypeScript move handles.
const SCRIPT_EXTS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// Calls whose first argument is a module specifier, beyond `import()` and `require()`.
const MODULE_CALLS: &[&str] = &[
    "require.resolve",
    "import.meta.resolve",
    "jest.mock",
    "jest.doMock",
    "jest.unmock",
    "jest.dontMock",
    "jest.setMock",
    "jest.requireActual",
    "jest.requireMock",
    "jest.createMockFromModule",
    "vi.mock",
    "vi.doMock",
    "vi.unmock",
    "vi.doUnmock",
    "vi.importActual",
    "vi.importMock",
];

/// Files that may name a script by path but that the adapter does not read.
const UNREAD_EXTS: &[&str] = &["vue", "svelte", "astro", "html", "mdx"];

/// Whether `e` (an extension without the dot) is one a TypeScript move handles.
pub(crate) fn is_script_ext(e: &str) -> bool {
    SCRIPT_EXTS.contains(&e)
}

/// Whether `path` is a TypeScript or JavaScript file a move handles.
pub(crate) fn is_script(path: &str) -> bool {
    is_script_ext(ext(path)) && !is_declaration(path)
}

fn is_declaration(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|e| path.ends_with(e))
}

/// What a TypeScript move needs to know.
#[derive(Debug, Clone)]
pub struct TsMove {
    /// The `tsconfig.json` (or `jsconfig.json`) that owns both ends, if any.
    pub tsconfig: Option<String>,
    /// The respelled specifiers, per file (paths as they are before the move).
    pub edits: BTreeMap<String, Vec<TextEdit>>,
    /// How many of the edits are references outside import statements (module-path calls,
    /// `declare module`, `/// <reference path>`).
    pub non_import_refs: usize,
}

/// Checks every precondition of a TypeScript/JavaScript move and computes its edits.
pub(crate) fn plan(model: &RepoModel, op: &MoveOp) -> Result<Plan, Precondition> {
    let ts = model.typescript();
    for p in [&op.from, &op.to] {
        if is_declaration(p) {
            return Err(Precondition::UnsupportedModule(format!(
                "`{p}` is a declaration file; declarations are not moved"
            )));
        }
    }
    let file = ts
        .files
        .get(&op.from)
        .ok_or_else(|| Precondition::SourceMissing(op.from.clone()))?;
    let pkg = file
        .package
        .map(|i| &ts.packages[i])
        .ok_or_else(|| Precondition::NoPackage(op.from.clone()))?;
    if file.role != FileRole::Source {
        return Err(Precondition::RoleChange {
            from: file.role,
            why: "only production source files move".to_string(),
        });
    }
    if let Some(d) = parent(&op.from).split('/').find(|d| non_source_dir(d)) {
        return Err(Precondition::RoleChange {
            from: file.role,
            why: format!("the source is under `{d}/`, which is not production code"),
        });
    }
    if stem(&op.from) == "index" {
        return Err(Precondition::UnsupportedModule(format!(
            "`{}` is its directory's module: importers name the directory, not the file",
            op.from
        )));
    }
    if stem(&op.to) == "index" {
        return Err(Precondition::DestinationIndex(op.to.clone()));
    }
    let base = op.to.rsplit('/').next().unwrap_or(&op.to);
    if base.starts_with('.') || stem(&op.to).is_empty() {
        return Err(Precondition::BadModuleName(op.to.clone()));
    }
    let dest_pkg = owner(&ts.packages, &op.to).map(|(_, p)| p);
    if dest_pkg.map(|p| &p.manifest) != Some(&pkg.manifest) {
        return Err(Precondition::CrossPackage {
            from: pkg.name.clone(),
            to: dest_pkg.map_or("(none)".to_string(), |p| p.name.clone()),
        });
    }
    let config = file.tsconfig.clone();
    let dest_config = ts.config_for(&op.to);
    if dest_config != config {
        let show = |c: &Option<String>| c.clone().unwrap_or_else(|| "no tsconfig".to_string());
        return Err(Precondition::CrossPackage {
            from: format!("{} ({})", pkg.name, show(&config)),
            to: format!("{} ({})", pkg.name, show(&dest_config)),
        });
    }
    let dest_role = ts.role_at(&op.to);
    if dest_role != FileRole::Source {
        return Err(Precondition::RoleChange {
            from: file.role,
            why: format!("a file at the destination is a {dest_role:?} file"),
        });
    }
    check_dest_role(file.role, &pkg.root, &op.to)?;
    let cfg = config.as_ref().and_then(|c| ts.configs.get(c));
    let under = |dir: &str| dir.is_empty() || op.to.starts_with(&format!("{dir}/"));
    let in_out_dir = cfg.and_then(|c| c.out_dir.as_deref()).is_some_and(&under);
    let outside_root = cfg
        .and_then(|c| c.root_dir.as_deref())
        .is_some_and(|d| !under(d));
    if skipped(&op.to) || in_out_dir || outside_root {
        return Err(Precondition::OutsideSourceRoots(op.to.clone()));
    }
    if let Some(p) = ts
        .packages
        .iter()
        .find(|p| p.entry_files.contains(&op.from))
    {
        return Err(Precondition::EntryPoint {
            manifest: p.manifest.clone(),
            file: op.from.clone(),
        });
    }
    let (edits, non_import_refs) = respell(model, ts, op, pkg)?;
    Ok(Plan {
        op: op.clone(),
        language: Language::TypeScript,
        package: pkg.name.clone(),
        package_root: pkg.root.clone(),
        rust: None,
        python: None,
        typescript: Some(TsMove {
            tsconfig: config,
            edits,
            non_import_refs,
        }),
        warnings: unread_mentions(model, pkg, op),
    })
}

/// Files of the package Bonsai does not read that mention the moved file's name.
fn unread_mentions(model: &RepoModel, pkg: &TsPackage, op: &MoveOp) -> Vec<String> {
    let needle = format!("/{}", stem(&op.from));
    model
        .files
        .iter()
        .filter(|f| pkg.contains(f) && UNREAD_EXTS.contains(&ext(f)) && !skipped(f))
        .filter(|f| std::fs::read_to_string(model.root.join(f)).is_ok_and(|t| t.contains(&needle)))
        .map(|f| {
            format!(
                "`{f}` mentions `{needle}`; Bonsai does not read .{} files, check it by hand",
                ext(f)
            )
        })
        .collect()
}

type Resolution = Result<String, UnresolvedKind>;

fn describe(r: &Resolution) -> String {
    match r {
        Ok(f) => format!("`{f}`"),
        Err(UnresolvedKind::Missing) => "no file".to_string(),
        Err(UnresolvedKind::External) => "an external package".to_string(),
    }
}

fn is_relative(spec: &str) -> bool {
    spec == "." || spec == ".." || spec.starts_with("./") || spec.starts_with("../")
}

/// A specifier split into its path and a `?query`/`#hash` suffix.
fn split_suffix(spec: &str) -> (&str, &str) {
    if spec.starts_with('#') {
        return (spec, "");
    }
    let at = spec.find(['?', '#']).unwrap_or(spec.len());
    spec.split_at(at)
}

/// The path of `target` relative to directory `dir`, as a specifier: `./x`, `../a/x`, `.`.
fn relative(dir: &str, target: &str) -> String {
    let a: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    let b: Vec<&str> = target.split('/').filter(|p| !p.is_empty()).collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let ups = a.len() - common;
    let rest = b[common..].join("/");
    match (ups, rest.is_empty()) {
        (0, true) => ".".to_string(),
        (0, false) => format!("./{rest}"),
        (n, true) => vec![".."; n].join("/"),
        (n, false) => format!("{}{rest}", "../".repeat(n)),
    }
}

/// The path without its extension.
fn strip_ext(path: &str) -> &str {
    let dir_len = path.rfind('/').map_or(0, |i| i + 1);
    match path[dir_len..].rfind('.') {
        Some(i) if i > 0 => &path[..dir_len + i],
        _ => path,
    }
}

/// The two file lists and resolvers, before and after the move.
struct World<'a> {
    ts: &'a TypeScriptProject,
    op: &'a MoveOp,
    index_before: &'a Index,
    index_after: &'a Index,
    before: Resolver<'a>,
    after: Resolver<'a>,
}

impl<'a> World<'a> {
    fn cfg(&self, file: &str) -> Option<&'a TsConfig> {
        let ts = self.ts;
        ts.files
            .get(file)
            .and_then(|f| f.tsconfig.as_ref())
            .and_then(|p| ts.configs.get(p))
    }

    fn after_path<'s>(&'s self, file: &'s str) -> &'s str {
        if file == self.op.from {
            &self.op.to
        } else {
            file
        }
    }

    fn hits(&self, r: &Resolution) -> bool {
        matches!(r, Ok(f) if *f == self.op.from)
    }

    fn expected(&self, before: &Resolution) -> Resolution {
        if self.hits(before) {
            Ok(self.op.to.clone())
        } else {
            before.clone()
        }
    }

    fn resolve_before(&self, file: &str, spec: &str) -> Resolution {
        self.before.resolve_file(spec, file, self.cfg(file))
    }

    fn resolve_after(&self, file: &str, spec: &str) -> Resolution {
        self.after
            .resolve_file(spec, self.after_path(file), self.cfg(file))
    }

    /// The written path `w` (a path that names the moved file) respelled for the destination,
    /// keeping its extension style: `a/x` → `b/x`, `a/x.js` → `b/x.js`, `a/x.ts` → `b/x.ts`.
    fn map(&self, w: &str) -> Option<String> {
        if w == self.op.from {
            return Some(self.op.to.clone());
        }
        let rest = w.strip_prefix(strip_ext(&self.op.from))?;
        (rest.is_empty() || (rest.starts_with('.') && !rest.contains('/')))
            .then(|| format!("{}{rest}", strip_ext(&self.op.to)))
    }

    /// The specifier `spec`, written in `file`, respelled for after the move.
    fn respell(&self, file: &str, spec: &str, before: &Resolution) -> Result<String, String> {
        let hits = self.hits(before);
        if !hits && file != self.op.from {
            return Ok(spec.to_string());
        }
        let (path, suffix) = split_suffix(spec);
        if is_relative(path) {
            let Some(written) = join_path(parent(file), path) else {
                return if hits {
                    Err("it climbs above the repository root".to_string())
                } else {
                    Ok(spec.to_string())
                };
            };
            let target = if hits {
                self.map(&written).ok_or_else(|| {
                    "it names the file in a form Bonsai cannot respell".to_string()
                })?
            } else {
                written
            };
            let mut out = relative(parent(self.after_path(file)), &target);
            if path.ends_with('/') && !out.ends_with('/') {
                out.push('/');
            }
            return Ok(format!("{out}{suffix}"));
        }
        if !hits {
            return Ok(spec.to_string());
        }
        self.alias_candidates(file, path)
            .into_iter()
            .map(|c| format!("{c}{suffix}"))
            .find(|c| self.resolve_after(file, c).as_deref() == Ok(self.op.to.as_str()))
            .ok_or_else(|| {
                "it is a package name, a `#` subpath import, or a `paths` alias that cannot \
                 name the new location"
                    .to_string()
            })
    }

    /// Specifiers a non-relative reference could use after the move: the same `paths` alias
    /// with a new capture, or the path from `baseUrl`.
    fn alias_candidates(&self, file: &str, path: &str) -> Vec<String> {
        let Some(cfg) = self.cfg(file) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for alias in &cfg.paths {
            let Some((pre, post)) = alias.pattern.split_once('*') else {
                continue;
            };
            let Some(cap) = path
                .strip_prefix(pre)
                .and_then(|r| r.strip_suffix(post))
                .filter(|_| path.len() >= pre.len() + post.len())
            else {
                continue;
            };
            for target in &alias.targets {
                let Some((t_pre, t_post)) = target.split_once('*') else {
                    continue;
                };
                let new_cap = self.map(&format!("{t_pre}{cap}{t_post}")).and_then(|w| {
                    w.strip_prefix(t_pre)
                        .and_then(|r| r.strip_suffix(t_post))
                        .map(str::to_string)
                });
                if let Some(c) = new_cap {
                    out.push(format!("{pre}{c}{post}"));
                }
            }
        }
        if let Some(base) = cfg.base_url.as_deref() {
            let mapped = join_path(base, path).and_then(|w| self.map(&w));
            if let Some(w) = mapped {
                let rel = if base.is_empty() {
                    Some(w.as_str())
                } else {
                    w.strip_prefix(&format!("{base}/"))
                };
                out.extend(rel.map(str::to_string));
            }
        }
        out
    }

    /// The file a `/// <reference path>` names: the exact file, else with `.ts`/`.d.ts`/`.tsx`.
    fn reference_target(&self, index: &Index, written: &str) -> Option<String> {
        if index.has(written) {
            return Some(written.to_string());
        }
        [".ts", ".d.ts", ".tsx"]
            .iter()
            .map(|e| format!("{written}{e}"))
            .find(|c| index.has(c))
    }
}

/// Collects the respellings, proving each one.
struct Collector<'w, 'a> {
    world: &'w World<'a>,
    pkg: &'w TsPackage,
    edits: BTreeMap<String, Vec<TextEdit>>,
    non_import: usize,
}

impl Collector<'_, '_> {
    /// Checks one reference and records its respelling.
    fn reference(
        &mut self,
        file: &str,
        line: u32,
        spec: &str,
        range: Range<usize>,
        non_import: bool,
    ) -> Result<(), Precondition> {
        let w = self.world;
        let before = w.resolve_before(file, spec);
        let refuse = |why: String| Precondition::UnrewritableReference {
            at: ScriptRef::boxed(file.to_string(), line, spec.to_string()),
            why,
        };
        let new_spec = w.respell(file, spec, &before).map_err(refuse)?;
        let after = w.resolve_after(file, &new_spec);
        let expected = w.expected(&before);
        if after != expected {
            if new_spec != spec || w.hits(&before) {
                return Err(refuse(format!(
                    "respelled as `{new_spec}` it would name {}",
                    describe(&after)
                )));
            }
            return Err(Precondition::ResolutionChange {
                at: ScriptRef::boxed(file.to_string(), line, spec.to_string()),
                before: describe(&before),
                after: describe(&after),
            });
        }
        self.record(file, line, spec, &new_spec, range, non_import)
    }

    fn record(
        &mut self,
        file: &str,
        line: u32,
        spec: &str,
        new_spec: &str,
        range: Range<usize>,
        non_import: bool,
    ) -> Result<(), Precondition> {
        if new_spec == spec {
            return Ok(());
        }
        let owner_manifest = owner(&self.world.ts.packages, file).map(|(_, p)| &p.manifest);
        if owner_manifest != Some(&self.pkg.manifest) {
            return Err(Precondition::UnrewritableReference {
                at: ScriptRef::boxed(file.to_string(), line, spec.to_string()),
                why: format!(
                    "the file is outside package `{}`; a move edits only its own package",
                    self.pkg.name
                ),
            });
        }
        self.edits
            .entry(file.to_string())
            .or_default()
            .push(TextEdit {
                start: range.start,
                end: range.end,
                new_text: new_spec.to_string(),
            });
        self.non_import += usize::from(non_import);
        Ok(())
    }

    /// String literals outside imports that may be module paths.
    fn strings(
        &mut self,
        file: &str,
        text: &str,
        imports: &[ImportStmt],
    ) -> Result<(), Precondition> {
        let w = self.world;
        let taken: BTreeSet<usize> = imports.iter().map(|i| i.range.start).collect();
        for lit in string_literals(file, text) {
            if taken.contains(&lit.range.start) || !is_relative(split_suffix(&lit.value).0) {
                continue;
            }
            let before = w.resolve_before(file, &lit.value);
            let moved = file == w.op.from;
            if lit.module_path {
                if moved || w.hits(&before) || text.contains(stem(&w.op.to)) {
                    self.reference(file, lit.line, &lit.value, lit.range, true)?;
                }
                continue;
            }
            if w.hits(&before) || (moved && before.is_ok()) {
                return Err(Precondition::UnrewritableReference {
                    at: ScriptRef::boxed(file.to_string(), lit.line, lit.value.clone()),
                    why: "it is a string outside any import, so Bonsai cannot tell whether it \
                          is a module path"
                        .to_string(),
                });
            }
        }
        Ok(())
    }

    /// `/// <reference path="…" />` directives.
    fn triple_slash(&mut self, file: &str, text: &str) -> Result<(), Precondition> {
        let w = self.world;
        for (line, range, value) in reference_paths(text) {
            let Some(written) = join_path(parent(file), &value) else {
                continue;
            };
            let before = w.reference_target(w.index_before, &written);
            let hits = before.as_deref() == Some(w.op.from.as_str());
            let moved = file == w.op.from;
            if !hits && !moved {
                let after = w.reference_target(w.index_after, &written);
                if after != before {
                    let show = |r: &Option<String>| r.clone().ok_or(UnresolvedKind::Missing);
                    return Err(Precondition::ResolutionChange {
                        at: ScriptRef::boxed(file.to_string(), line, value),
                        before: describe(&show(&before)),
                        after: describe(&show(&after)),
                    });
                }
                continue;
            }
            let target = if hits { w.map(&written) } else { Some(written) };
            let new_spec = target.map(|t| relative(parent(w.after_path(file)), &t));
            let after = new_spec.as_ref().and_then(|s| {
                join_path(parent(w.after_path(file)), s)
                    .and_then(|p| w.reference_target(w.index_after, &p))
            });
            let expected = if hits { Some(w.op.to.clone()) } else { before };
            match new_spec {
                Some(s) if after == expected => {
                    self.record(file, line, &value, &s, range, true)?;
                }
                _ => {
                    return Err(Precondition::UnrewritableReference {
                        at: ScriptRef::boxed(file.to_string(), line, value),
                        why: "the `/// <reference path>` cannot be respelled".to_string(),
                    })
                }
            }
        }
        Ok(())
    }
}

/// Computes and proves every respelling of `op`: per-file edits and the count of references
/// outside imports.
fn respell(
    model: &RepoModel,
    ts: &TypeScriptProject,
    op: &MoveOp,
    pkg: &TsPackage,
) -> Result<(BTreeMap<String, Vec<TextEdit>>, usize), Precondition> {
    let (before, after) = file_lists(model, op);
    let (index_before, index_after) = (Index::new(&before), Index::new(&after));
    let world = World {
        ts,
        op,
        index_before: &index_before,
        index_after: &index_after,
        before: Resolver::new(&index_before, &ts.packages, &ts.configs),
        after: Resolver::new(&index_after, &ts.packages, &ts.configs),
    };
    let mut c = Collector {
        world: &world,
        pkg,
        edits: BTreeMap::new(),
        non_import: 0,
    };
    let stems = [stem(&op.from), stem(&op.to)];
    for (file, f) in &ts.files {
        for st in &f.parsed.imports {
            c.reference(file, st.line, &st.spec, st.range.clone(), false)?;
        }
        let mentions = *file == op.from || stems.iter().any(|s| f.text.contains(s));
        if mentions {
            c.strings(file, &f.text, &f.parsed.imports)?;
        }
        if f.text.contains("<reference") {
            c.triple_slash(file, &f.text)?;
        }
    }
    Ok((c.edits, c.non_import))
}

/// The repository's file list as the adapter reads it, before and after the move.
fn file_lists(model: &RepoModel, op: &MoveOp) -> (Vec<String>, Vec<String>) {
    let before: Vec<String> = model
        .files
        .iter()
        .filter(|f| !skipped(f))
        .cloned()
        .collect();
    let after = before
        .iter()
        .map(|f| {
            if *f == op.from {
                op.to.clone()
            } else {
                f.clone()
            }
        })
        .collect();
    (before, after)
}

/// A string literal in source.
struct Literal {
    value: String,
    range: Range<usize>,
    line: u32,
    /// The first argument of a module-path call, or an ambient module name.
    module_path: bool,
}

fn parse_tree(file: &str, text: &str) -> Option<tree_sitter::Tree> {
    let language = match Dialect::of(file)? {
        Dialect::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        Dialect::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
    };
    let mut parser = Parser::new();
    parser.set_language(&language.into()).ok()?;
    parser.parse(text, None)
}

/// Every plain string literal (and template literal without substitutions) in `text`.
fn string_literals(file: &str, text: &str) -> Vec<Literal> {
    let Some(tree) = parse_tree(file, text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        let literal = match n.kind() {
            "string" => true,
            "template_string" => {
                let mut cursor = n.walk();
                let plain = !n
                    .named_children(&mut cursor)
                    .any(|c| c.kind() == "template_substitution");
                plain
            }
            _ => false,
        };
        if literal {
            let (s, e) = (n.start_byte(), n.end_byte());
            if e >= s + 2 {
                out.push(Literal {
                    value: text[s + 1..e - 1].to_string(),
                    range: s + 1..e - 1,
                    line: n.start_position().row as u32 + 1,
                    module_path: module_position(text, n),
                });
            }
            continue;
        }
        let mut cursor = n.walk();
        stack.extend(n.named_children(&mut cursor));
    }
    out
}

/// Whether string node `n` is a module path by its position.
fn module_position(text: &str, n: Node<'_>) -> bool {
    let Some(p) = n.parent() else {
        return false;
    };
    if p.kind() == "module" {
        return p.child_by_field_name("name") == Some(n);
    }
    if p.kind() != "arguments" {
        return false;
    }
    let mut cursor = p.walk();
    if p.named_children(&mut cursor).next() != Some(n) {
        return false;
    }
    let Some(call) = p.parent().filter(|c| c.kind() == "call_expression") else {
        return false;
    };
    let Some(callee) = call.child_by_field_name("function") else {
        return false;
    };
    let name: String = text[callee.start_byte()..callee.end_byte()]
        .split_whitespace()
        .collect();
    callee.kind() == "import" || name == "require" || MODULE_CALLS.contains(&name.as_str())
}

/// `/// <reference path="…" />` directives: (1-based line, byte range of the path, path).
fn reference_paths(text: &str) -> Vec<(u32, Range<usize>, String)> {
    let mut out = Vec::new();
    let mut offset = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += line.len();
        let trimmed = line.trim_start();
        if !trimmed.starts_with("///") {
            continue;
        }
        let Some(r) = line.find("<reference") else {
            continue;
        };
        let Some(p) = line[r..].find("path").map(|p| r + p + 4) else {
            continue;
        };
        let rest = &line[p..];
        let after_eq = rest.trim_start();
        let Some(after_eq) = after_eq.strip_prefix('=') else {
            continue;
        };
        let value = after_eq.trim_start();
        let Some(quote) = value.chars().next().filter(|q| *q == '"' || *q == '\'') else {
            continue;
        };
        let value_start = line.len() - value.len() + 1;
        let Some(len) = line[value_start..].find(quote) else {
            continue;
        };
        out.push((
            i as u32 + 1,
            start + value_start..start + value_start + len,
            line[value_start..value_start + len].to_string(),
        ));
    }
    out
}

/// Checks a language server's edit of a TypeScript move: applied in memory, every module
/// reference of every file must resolve as the plan requires. `Err` says why not.
pub(crate) fn check_edit(
    model: &RepoModel,
    plan: &Plan,
    edit: &WorkspaceEdit,
) -> Result<(), String> {
    let tm = plan
        .typescript
        .as_ref()
        .ok_or_else(|| "not a TypeScript plan".to_string())?;
    if tm.non_import_refs > 0 {
        return Err(format!(
            "{} reference(s) outside import statements need respelling, which the server's \
             answer cannot be checked for",
            tm.non_import_refs
        ));
    }
    let ts = model.typescript();
    let op = &plan.op;
    if let Some(f) = edit.files.iter().find(|f| !ts.files.contains_key(&f.file)) {
        return Err(format!(
            "it edits `{}`, which is not a script Bonsai reads",
            f.file
        ));
    }
    let manifest = |file: &str| owner(&ts.packages, file).map(|(_, p)| p.manifest.clone());
    let own = manifest(&op.from);
    if let Some(f) = edit.files.iter().find(|f| manifest(&f.file) != own) {
        return Err(format!(
            "it edits `{}`, which is in another package",
            f.file
        ));
    }
    let (before, after) = file_lists(model, op);
    let (index_before, index_after) = (Index::new(&before), Index::new(&after));
    let w = World {
        ts,
        op,
        index_before: &index_before,
        index_after: &index_after,
        before: Resolver::new(&index_before, &ts.packages, &ts.configs),
        after: Resolver::new(&index_after, &ts.packages, &ts.configs),
    };
    for (file, f) in &ts.files {
        let edited = edit.files.iter().find(|e| e.file == *file);
        let now = match edited {
            Some(e) => {
                crate::edits::check_edits(file, &f.text, &e.edits).map_err(|e| e.to_string())?;
                let text = apply_edits(&f.text, &e.edits);
                let dialect =
                    Dialect::of(file).ok_or_else(|| format!("`{file}` has no dialect"))?;
                syntax::parse(&text, dialect, false).imports
            }
            None => f.parsed.imports.clone(),
        };
        if now.len() != f.parsed.imports.len() {
            return Err(format!("it changes the number of imports in `{file}`"));
        }
        for (old, new) in f.parsed.imports.iter().zip(&now) {
            let expected = w.expected(&w.resolve_before(file, &old.spec));
            let got = w.resolve_after(file, &new.spec);
            if got != expected {
                return Err(format!(
                    "`{file}:{}`: `{}` would name {} instead of {}",
                    new.line,
                    new.spec,
                    describe(&got),
                    describe(&expected)
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{hash, EditSource, FileEdit};

    #[test]
    fn a_server_edit_is_checked_by_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write("package.json", "{ \"name\": \"p\" }\n");
        write("src/a.ts", "export const a = 1;\n");
        let b = "import { a } from './a';\nexport const b = a;\n";
        write("src/b.ts", b);
        let model = RepoModel::load(root).unwrap();
        let op = MoveOp {
            from: "src/a.ts".into(),
            to: "src/c/a.ts".into(),
        };
        let planned = plan(&model, &op).unwrap();
        let at = b.find("./a").unwrap();
        let edit_with = |new_text: &str| WorkspaceEdit {
            files: vec![FileEdit {
                file: "src/b.ts".into(),
                before_hash: hash(b.as_bytes()),
                edits: vec![TextEdit {
                    start: at,
                    end: at + 3,
                    new_text: new_text.into(),
                }],
            }],
            source: EditSource::Lsp("test".into()),
        };
        assert_eq!(check_edit(&model, &planned, &edit_with("./c/a")), Ok(()));
        assert_eq!(check_edit(&model, &planned, &edit_with("./c/a.js")), Ok(()));
        let wrong = check_edit(&model, &planned, &edit_with("./c/b")).unwrap_err();
        assert!(wrong.contains("src/b.ts:1"), "{wrong}");
        let none = WorkspaceEdit {
            files: Vec::new(),
            source: EditSource::Lsp("test".into()),
        };
        assert!(check_edit(&model, &planned, &none).is_err());
    }

    #[test]
    fn relative_specifiers() {
        assert_eq!(relative("src/a", "src/a/x"), "./x");
        assert_eq!(relative("src/a", "src/b/x.js"), "../b/x.js");
        assert_eq!(relative("", "src/x"), "./src/x");
        assert_eq!(relative("src/a/b", "x"), "../../../x");
        assert_eq!(relative("src/a", "src/a"), ".");
        assert_eq!(relative("src/a/b", "src/a"), "..");
    }

    #[test]
    fn suffixes_and_extensions() {
        assert_eq!(split_suffix("./x?raw"), ("./x", "?raw"));
        assert_eq!(split_suffix("#internal/x"), ("#internal/x", ""));
        assert_eq!(strip_ext("a/b.c/x.ts"), "a/b.c/x");
        assert_eq!(strip_ext("a/b.c/x"), "a/b.c/x");
        assert_eq!(strip_ext("a/.x"), "a/.x");
    }

    #[test]
    fn triple_slash_paths_are_found_with_their_ranges() {
        let text = "// x\n/// <reference path=\"../a/x.ts\" />\n///<reference types='node'/>\n";
        let found = reference_paths(text);
        assert_eq!(found.len(), 1);
        let (line, range, value) = &found[0];
        assert_eq!((*line, value.as_str()), (2, "../a/x.ts"));
        assert_eq!(&text[range.clone()], "../a/x.ts");
    }

    #[test]
    fn module_paths_are_told_from_other_strings() {
        let text = "jest.mock('./a');\nvi.mock(`./b`);\nconst s = './c';\nfoo('./d');\nimport(`./e`);\ndeclare module './f' {}\n";
        let lits = string_literals("t.ts", text);
        let by: BTreeMap<&str, bool> = lits
            .iter()
            .map(|l| (l.value.as_str(), l.module_path))
            .collect();
        assert!(by["./a"]);
        assert!(by["./b"]);
        assert!(!by["./c"]);
        assert!(!by["./d"]);
        assert!(by["./e"]);
        assert!(by["./f"]);
    }
}

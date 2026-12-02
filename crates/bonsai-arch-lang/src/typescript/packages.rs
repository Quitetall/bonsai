//! npm packages, read from `package.json`.
//!
//! Every `package.json` with a `name` is a package; the owner of a file is the deepest package
//! directory containing it. Workspace declarations (`workspaces` in `package.json`, `packages:`
//! in `pnpm-workspace.yaml`, parsed line by line) are recorded as [`Workspace`] but do not
//! filter anything: a named `package.json` inside a workspace glob and one outside it are both
//! packages, since a package that nobody installs is still code somebody reads.
//!
//! Entry points are what the manifest declares: `main`, `module`, `types`/`typings`, and every
//! target in `exports` (string, subpath map, and nested conditions all flattened, one
//! [`EntryPoint`] per target). The `imports` map (`#alias` specifiers) is kept the same way.

use serde_json::Value;
use std::collections::BTreeSet;

/// One target a manifest points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryPoint {
    /// The subpath it serves: `"."`, `"./feature"`, `"./*"`, or `"#alias"` for `imports`.
    pub subpath: String,
    /// The condition names on the way to it (`["import", "types"]`); `main`, `module` and
    /// `types` for the legacy fields.
    pub conditions: Vec<String>,
    /// The target file as a repository-relative path (`dist/index.js` need not exist).
    pub target: String,
}

/// One npm package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsPackage {
    /// The `name` field.
    pub name: String,
    /// Repository-relative path of its `package.json`.
    pub manifest: String,
    /// The package directory, `""` at the repository root.
    pub root: String,
    /// Declared entry points: `main`, `module`, `types`, `exports`.
    pub entries: Vec<EntryPoint>,
    /// The `imports` map.
    pub imports: Vec<EntryPoint>,
    /// The nearest `tsconfig.json` (or `jsconfig.json`) at or above the package directory.
    pub tsconfig: Option<String>,
    /// Repository files the entry points resolve to, after `.js`/`dist` mapping back to source
    /// and the `src/index.*` fallback. Filled in once imports are resolved.
    pub entry_files: Vec<String>,
}

impl TsPackage {
    /// True when `file` lies inside the package directory.
    pub fn contains(&self, file: &str) -> bool {
        self.root.is_empty() || file.starts_with(&format!("{}/", self.root))
    }
}

/// A workspace declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// The file that declares it (`package.json` or `pnpm-workspace.yaml`).
    pub manifest: String,
    /// Member globs as written (`packages/*`, `!packages/x`).
    pub globs: Vec<String>,
}

/// `dir` joined with `rel`, normalized: `.` dropped, `..` applied. `None` when it would climb
/// above the repository root. A leading `/` in `rel` is taken as the repository root.
pub fn join_path(dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = if rel.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

/// Every package and workspace declaration among `files`; `read` returns a file's text.
pub fn discover(
    files: &[String],
    read: &dyn Fn(&str) -> Option<String>,
) -> (Vec<TsPackage>, Vec<Workspace>) {
    let mut packages = Vec::new();
    let mut workspaces = Vec::new();
    for file in files {
        let (dir, name) = file.rsplit_once('/').unwrap_or(("", file));
        match name {
            "package.json" => {
                let Some(json) = read(file).and_then(|t| serde_json::from_str::<Value>(&t).ok())
                else {
                    continue;
                };
                if let Some(globs) = workspace_globs(&json) {
                    workspaces.push(Workspace {
                        manifest: file.clone(),
                        globs,
                    });
                }
                if let Some(pkg) = package(&json, file, dir) {
                    packages.push(pkg);
                }
            }
            "pnpm-workspace.yaml" => {
                if let Some(globs) = read(file).map(|t| pnpm_globs(&t)) {
                    workspaces.push(Workspace {
                        manifest: file.clone(),
                        globs,
                    });
                }
            }
            _ => {}
        }
    }
    packages.sort_by(|a, b| a.root.cmp(&b.root));
    (packages, workspaces)
}

fn package(json: &Value, manifest: &str, dir: &str) -> Option<TsPackage> {
    let name = json.get("name")?.as_str()?.to_string();
    let mut entries = Vec::new();
    for (field, label) in [
        ("main", "main"),
        ("module", "module"),
        ("types", "types"),
        ("typings", "types"),
    ] {
        if let Some(target) = json
            .get(field)
            .and_then(Value::as_str)
            .and_then(|s| join_path(dir, s))
        {
            entries.push(EntryPoint {
                subpath: ".".into(),
                conditions: vec![label.into()],
                target,
            });
        }
    }
    if let Some(exports) = json.get("exports") {
        // A bare string, array or condition object stands for the "." subpath.
        let is_map = exports
            .as_object()
            .is_some_and(|m| m.keys().any(|k| k.starts_with('.')));
        if is_map {
            flatten_map(exports, dir, &mut entries);
        } else {
            flatten(exports, ".", &mut Vec::new(), dir, &mut entries);
        }
    }
    let mut imports = Vec::new();
    if let Some(map) = json.get("imports") {
        flatten_map(map, dir, &mut imports);
    }
    Some(TsPackage {
        name,
        manifest: manifest.to_string(),
        root: dir.to_string(),
        entries,
        imports,
        tsconfig: None,
        entry_files: Vec::new(),
    })
}

/// `{ "./a": …, "./b": … }`: one subpath per key.
fn flatten_map(map: &Value, dir: &str, out: &mut Vec<EntryPoint>) {
    if let Some(obj) = map.as_object() {
        for (subpath, value) in obj {
            flatten(value, subpath, &mut Vec::new(), dir, out);
        }
    }
}

/// A target, or nested conditions and fallback arrays leading to targets.
fn flatten(
    value: &Value,
    subpath: &str,
    conditions: &mut Vec<String>,
    dir: &str,
    out: &mut Vec<EntryPoint>,
) {
    match value {
        Value::String(s) => {
            if let Some(target) = join_path(dir, s) {
                out.push(EntryPoint {
                    subpath: subpath.to_string(),
                    conditions: conditions.clone(),
                    target,
                });
            }
        }
        Value::Array(list) => {
            for v in list {
                flatten(v, subpath, conditions, dir, out);
            }
        }
        Value::Object(map) => {
            for (cond, v) in map {
                conditions.push(cond.clone());
                flatten(v, subpath, conditions, dir, out);
                conditions.pop();
            }
        }
        _ => {}
    }
}

fn workspace_globs(json: &Value) -> Option<Vec<String>> {
    let list = match json.get("workspaces")? {
        Value::Array(a) => a,
        Value::Object(o) => o.get("packages")?.as_array()?,
        _ => return None,
    };
    Some(
        list.iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
    )
}

/// The `packages:` list of a `pnpm-workspace.yaml`: the `- 'glob'` lines under it. Anything
/// else in the file (settings, overrides) is ignored.
fn pnpm_globs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !line.starts_with([' ', '\t', '-']) {
            inside = trimmed.starts_with("packages:");
            continue;
        }
        if inside {
            if let Some(item) = trimmed.strip_prefix('-') {
                let item = item.split(" #").next().unwrap_or(item).trim();
                out.push(item.trim_matches(['\'', '"']).to_string());
            }
        }
    }
    out
}

/// The deepest package whose directory contains `file`.
pub fn owner<'a>(packages: &'a [TsPackage], file: &str) -> Option<(usize, &'a TsPackage)> {
    packages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.contains(file))
        .max_by_key(|(_, p)| p.root.len())
}

/// Sorted directory names of every package, for role decisions.
pub fn roots(packages: &[TsPackage]) -> BTreeSet<&str> {
    packages.iter().map(|p| p.root.as_str()).collect()
}

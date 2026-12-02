//! Cargo packages and their build targets, read from every `Cargo.toml` in the file list.
//!
//! Every manifest with a `[package]` table is a package, wherever it sits: a repository may
//! hold several independent workspaces, and each crate's boundary matters (`crate::` means
//! something different on each side of it). Targets follow Cargo's rules: explicit
//! `[lib]`/`[[bin]]`/`[[test]]`/`[[bench]]`/`[[example]]` paths, plus auto-discovery unless
//! `autobins = false` and friends turn it off.

use std::collections::BTreeSet;

/// One Cargo package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// Repository-relative manifest path.
    pub manifest: String,
    /// The manifest's directory, `""` at the repository root.
    pub root: String,
    /// `publish = false` was declared.
    pub unpublished: bool,
    pub targets: Vec<Target>,
}

impl Package {
    /// `rel` under this package's directory.
    pub fn path(&self, rel: &str) -> String {
        if self.root.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{rel}", self.root)
        }
    }

    /// True when `file` lies inside the package directory.
    pub fn contains(&self, file: &str) -> bool {
        self.root.is_empty() || file.starts_with(&format!("{}/", self.root))
    }

    pub fn lib(&self) -> Option<&Target> {
        self.targets.iter().find(|t| t.kind == TargetKind::Lib)
    }
}

/// The kind of a Cargo build target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TargetKind {
    Lib,
    Bin,
    Test,
    Bench,
    Example,
    Build,
}

/// A build target and its crate-root file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub kind: TargetKind,
    pub name: String,
    pub root_file: String,
}

/// Every package among `files`; `read` returns a file's text.
pub fn discover(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Vec<Package> {
    let present: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let mut packages: Vec<Package> = files
        .iter()
        .filter(|f| *f == "Cargo.toml" || f.ends_with("/Cargo.toml"))
        .filter_map(|manifest| {
            let table: toml::Table = read(manifest)?.parse().ok()?;
            package(manifest, &table, &present)
        })
        .collect();
    packages.sort_by(|a, b| a.root.cmp(&b.root));
    packages
}

/// The package whose directory most closely contains `file`.
pub fn owner<'a>(packages: &'a [Package], file: &str) -> Option<&'a Package> {
    packages
        .iter()
        .filter(|p| p.contains(file))
        .max_by_key(|p| p.root.len())
}

fn package(manifest: &str, table: &toml::Table, present: &BTreeSet<&str>) -> Option<Package> {
    let meta = table.get("package")?.as_table()?;
    let name = meta.get("name")?.as_str()?.to_string();
    let root = manifest
        .strip_suffix("Cargo.toml")
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string();
    let mut pkg = Package {
        name: name.clone(),
        manifest: manifest.to_string(),
        root,
        unpublished: meta.get("publish").and_then(toml::Value::as_bool) == Some(false),
        targets: Vec::new(),
    };
    let auto = |key: &str| meta.get(key).and_then(toml::Value::as_bool) != Some(false);
    let has = |rel: &str| present.contains(pkg.path(rel).as_str());
    let mut targets = Vec::new();

    // [lib]
    let lib = table.get("lib").and_then(toml::Value::as_table);
    let lib_path = lib
        .and_then(|l| l.get("path"))
        .and_then(toml::Value::as_str)
        .map(str::to_string)
        .or_else(|| has("src/lib.rs").then(|| "src/lib.rs".to_string()));
    if let Some(path) = lib_path {
        let lib_name = lib
            .and_then(|l| l.get("name"))
            .and_then(toml::Value::as_str)
            .map_or_else(|| name.replace('-', "_"), str::to_string);
        targets.push((TargetKind::Lib, lib_name, path));
    }

    // Explicit [[bin]], [[test]], [[bench]], [[example]].
    for (key, kind, dir) in [
        ("bin", TargetKind::Bin, "src/bin"),
        ("test", TargetKind::Test, "tests"),
        ("bench", TargetKind::Bench, "benches"),
        ("example", TargetKind::Example, "examples"),
    ] {
        for entry in table
            .get(key)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_table)
        {
            let Some(tname) = entry.get("name").and_then(toml::Value::as_str) else {
                continue;
            };
            let path = entry
                .get("path")
                .and_then(toml::Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    let flat = format!("{dir}/{tname}.rs");
                    let nested = format!("{dir}/{tname}/main.rs");
                    if kind == TargetKind::Bin && tname == name && has("src/main.rs") {
                        Some("src/main.rs".to_string())
                    } else if has(&flat) {
                        Some(flat)
                    } else if has(&nested) {
                        Some(nested)
                    } else {
                        None
                    }
                });
            if let Some(path) = path {
                targets.push((kind, tname.to_string(), path));
            }
        }
    }

    // Auto-discovered targets.
    let explicit: BTreeSet<String> = targets.iter().map(|t| t.2.clone()).collect();
    let mut add = |kind: TargetKind, tname: String, rel: String| {
        if !explicit.contains(&rel) && !targets.iter().any(|t| t.2 == rel) {
            targets.push((kind, tname, rel));
        }
    };
    if auto("autobins") {
        if has("src/main.rs") {
            add(TargetKind::Bin, name.clone(), "src/main.rs".into());
        }
        for (tname, rel) in children(present, &pkg, "src/bin") {
            add(TargetKind::Bin, tname, rel);
        }
    }
    for (key, kind, dir) in [
        ("autotests", TargetKind::Test, "tests"),
        ("autobenches", TargetKind::Bench, "benches"),
        ("autoexamples", TargetKind::Example, "examples"),
    ] {
        if auto(key) {
            for (tname, rel) in children(present, &pkg, dir) {
                add(kind, tname, rel);
            }
        }
    }

    // Build script: `build = "path"`, `build = false`, or `build.rs` by default.
    match meta.get("build") {
        Some(toml::Value::String(path)) => {
            add(TargetKind::Build, "build-script".into(), path.clone())
        }
        Some(toml::Value::Boolean(false)) => {}
        _ if has("build.rs") => add(TargetKind::Build, "build-script".into(), "build.rs".into()),
        _ => {}
    }

    pkg.targets = targets
        .into_iter()
        .map(|(kind, name, rel)| Target {
            kind,
            name,
            root_file: pkg.path(&rel),
        })
        .collect();
    pkg.targets
        .sort_by(|a, b| (a.kind, &a.root_file).cmp(&(b.kind, &b.root_file)));
    Some(pkg)
}

/// Auto-discovered targets in `dir`: `dir/<name>.rs` and `dir/<name>/main.rs`, as
/// (target name, package-relative path).
fn children(present: &BTreeSet<&str>, pkg: &Package, dir: &str) -> Vec<(String, String)> {
    let prefix = format!("{}/", pkg.path(dir));
    let mut out = Vec::new();
    for file in present.range(prefix.as_str()..) {
        let Some(rest) = file.strip_prefix(&prefix) else {
            break;
        };
        let rel = &file[pkg.path("").len()..].trim_start_matches('/');
        match rest.split('/').collect::<Vec<_>>()[..] {
            [single] if single.ends_with(".rs") => {
                out.push((single.trim_end_matches(".rs").to_string(), rel.to_string()))
            }
            [sub, "main.rs"] => out.push((sub.to_string(), rel.to_string())),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discover_in(files: &[(&str, &str)]) -> Vec<Package> {
        let list: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
        let map: std::collections::BTreeMap<String, String> = files
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect();
        discover(&list, &|p| map.get(p).cloned())
    }

    #[test]
    fn auto_and_explicit_targets() {
        let pkgs = discover_in(&[
            ("Cargo.toml", "[package]\nname = \"my-crate\"\n\n[[bin]]\nname = \"tool\"\npath = \"cli/tool.rs\"\n\n[[test]]\nname = \"x\"\npath = \"tests/x_suite.rs\"\n"),
            ("build.rs", ""),
            ("cli/tool.rs", ""),
            ("src/lib.rs", ""),
            ("src/main.rs", ""),
            ("src/bin/extra.rs", ""),
            ("src/bin/multi/main.rs", ""),
            ("src/bin/multi/helper.rs", ""),
            ("tests/it.rs", ""),
            ("tests/x_suite.rs", ""),
            ("tests/common/mod.rs", ""),
            ("benches/speed.rs", ""),
            ("examples/demo.rs", ""),
        ]);
        assert_eq!(pkgs.len(), 1);
        let got: Vec<_> = pkgs[0]
            .targets
            .iter()
            .map(|t| (t.kind, t.name.as_str(), t.root_file.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (TargetKind::Lib, "my_crate", "src/lib.rs"),
                (TargetKind::Bin, "tool", "cli/tool.rs"),
                (TargetKind::Bin, "extra", "src/bin/extra.rs"),
                (TargetKind::Bin, "multi", "src/bin/multi/main.rs"),
                (TargetKind::Bin, "my-crate", "src/main.rs"),
                (TargetKind::Test, "it", "tests/it.rs"),
                (TargetKind::Test, "x", "tests/x_suite.rs"),
                (TargetKind::Bench, "speed", "benches/speed.rs"),
                (TargetKind::Example, "demo", "examples/demo.rs"),
                (TargetKind::Build, "build-script", "build.rs"),
            ]
        );
    }

    #[test]
    fn nested_workspaces_and_owner() {
        let pkgs = discover_in(&[
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/a\"]\n"),
            (
                "crates/a/Cargo.toml",
                "[package]\nname = \"a\"\npublish = false\n",
            ),
            ("crates/a/src/lib.rs", ""),
            (
                "tools/standalone/Cargo.toml",
                "[package]\nname = \"s\"\n[workspace]\n",
            ),
            ("tools/standalone/src/main.rs", ""),
        ]);
        let names: Vec<_> = pkgs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["a", "s"]);
        assert!(pkgs[0].unpublished);
        assert_eq!(owner(&pkgs, "crates/a/src/lib.rs").unwrap().name, "a");
        assert_eq!(
            owner(&pkgs, "tools/standalone/src/main.rs").unwrap().name,
            "s"
        );
        assert!(owner(&pkgs, "README.md").is_none());
    }

    #[test]
    fn auto_discovery_can_be_disabled() {
        let pkgs = discover_in(&[
            (
                "Cargo.toml",
                "[package]\nname = \"p\"\nautotests = false\nbuild = false\n",
            ),
            ("build.rs", ""),
            ("src/lib.rs", ""),
            ("tests/it.rs", ""),
        ]);
        let kinds: Vec<_> = pkgs[0].targets.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, [TargetKind::Lib]);
    }
}

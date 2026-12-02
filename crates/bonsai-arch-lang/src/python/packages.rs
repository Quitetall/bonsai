//! Python projects and their import roots, read from `pyproject.toml`, `setup.cfg` and
//! `setup.py`.
//!
//! A project is a directory with a `pyproject.toml` that has a `[project]` (or
//! `[tool.poetry]`) name, or with a `setup.cfg`/`setup.py` and no such `pyproject.toml`.
//! A `pyproject.toml` with only tool tables (a pytest anchor) is not a project. A
//! repository may hold many projects; the owner of a file is the deepest project root
//! containing it.
//!
//! An *import root* is a directory whose subdirectories and `.py` files are top-level
//! importable names. Where the build config states the layout it is believed, in this
//! order: `[tool.maturin] python-source`, `[tool.setuptools]` (`package-dir`,
//! `packages.find.where`, `packages`/`py-modules`, which mean the project directory),
//! `[tool.hatch.build.targets.wheel] packages`/`sources`, `[tool.poetry] packages`, then
//! `setup.cfg` (`[options] package_dir`, `[options.packages.find] where`). With no stated
//! layout: `src/` when it holds Python files, else the project directory. An explicit but
//! empty `packages = []` means no import roots. A `setup.py` is not executed or parsed,
//! so a `setup.py`-only project gets the default layout.

use std::collections::{BTreeMap, BTreeSet};

/// One Python project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyProject {
    /// The distribution name (`setup.cfg`/`setup.py` projects without one: the directory
    /// name).
    pub name: String,
    /// Repository-relative path of the file that declares the project.
    pub manifest: String,
    /// The project directory, `""` at the repository root.
    pub root: String,
    /// Repository-relative import root directories, `""` for the repository root.
    pub import_roots: Vec<String>,
    /// Dotted names of compiled extension modules (`[tool.maturin] module-name`): an import
    /// of one that has no Python file is external, not missing.
    pub native_modules: Vec<String>,
}

impl PyProject {
    /// True when `file` lies inside the project directory.
    pub fn contains(&self, file: &str) -> bool {
        self.root.is_empty() || file.starts_with(&format!("{}/", self.root))
    }
}

/// Every project among `files`; `read` returns a file's text.
pub fn discover(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Vec<PyProject> {
    let present: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let py: Vec<&str> = files
        .iter()
        .map(String::as_str)
        .filter(|f| f.ends_with(".py"))
        .collect();
    let has_py = |dir: &str| {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        py.iter().any(|f| f.starts_with(&prefix))
    };
    let mut by_dir: BTreeMap<String, PyProject> = BTreeMap::new();

    for manifest in files.iter().filter(|f| file_name(f) == "pyproject.toml") {
        let Some(table) = read(manifest).and_then(|t| t.parse::<toml::Table>().ok()) else {
            continue;
        };
        let Some(name) = project_name(&table) else {
            continue;
        };
        let dir = dir_of(manifest);
        let cfg = present
            .contains(join(&dir, "setup.cfg").as_str())
            .then(|| read(&join(&dir, "setup.cfg")).map(|t| ini(&t)))
            .flatten();
        let (import_roots, native_modules) = layout(&dir, Some(&table), cfg.as_ref(), &has_py);
        by_dir.insert(
            dir.clone(),
            PyProject {
                name,
                manifest: manifest.clone(),
                root: dir,
                import_roots,
                native_modules,
            },
        );
    }

    for manifest in files
        .iter()
        .filter(|f| matches!(file_name(f), "setup.cfg" | "setup.py"))
    {
        let dir = dir_of(manifest);
        if by_dir.contains_key(&dir) {
            continue;
        }
        // Prefer setup.cfg's metadata whichever file we met first.
        let cfg_path = join(&dir, "setup.cfg");
        let cfg = present
            .contains(cfg_path.as_str())
            .then(|| read(&cfg_path).map(|t| ini(&t)))
            .flatten();
        let name = cfg
            .as_ref()
            .and_then(|c| c.get("metadata")?.get("name").cloned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| match file_name(&dir) {
                "" => "(root)".to_string(),
                base => base.to_string(),
            });
        let (import_roots, native_modules) = layout(&dir, None, cfg.as_ref(), &has_py);
        by_dir.insert(
            dir.clone(),
            PyProject {
                name,
                manifest: if cfg.is_some() {
                    cfg_path
                } else {
                    manifest.clone()
                },
                root: dir,
                import_roots,
                native_modules,
            },
        );
    }
    // BTreeMap order: shorter prefixes first, stable.
    by_dir.into_values().collect()
}

/// The project whose directory most closely contains `file`.
pub fn owner<'a>(projects: &'a [PyProject], file: &str) -> Option<&'a PyProject> {
    projects
        .iter()
        .filter(|p| p.contains(file))
        .max_by_key(|p| p.root.len())
}

fn project_name(table: &toml::Table) -> Option<String> {
    let from = |t: Option<&toml::Value>| t?.as_table()?.get("name")?.as_str().map(str::to_string);
    from(table.get("project")).or_else(|| from(table.get("tool")?.as_table()?.get("poetry")))
}

type Ini = BTreeMap<String, BTreeMap<String, String>>;

/// Import roots and native module names of the project at `dir`.
fn layout(
    dir: &str,
    table: Option<&toml::Table>,
    cfg: Option<&Ini>,
    has_py: &dyn Fn(&str) -> bool,
) -> (Vec<String>, Vec<String>) {
    let mut roots: Vec<String> = Vec::new();
    let mut native = Vec::new();
    let mut declared = false;
    let tool = table
        .and_then(|t| t.get("tool"))
        .and_then(toml::Value::as_table);
    let sub = |t: &'_ toml::Table, key: &str| t.get(key).and_then(toml::Value::as_table).cloned();
    let strs = |v: Option<&toml::Value>| -> Vec<String> {
        v.and_then(toml::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };

    if let Some(tool) = tool {
        if let Some(maturin) = sub(tool, "maturin") {
            declared = true;
            let source = maturin
                .get("python-source")
                .and_then(toml::Value::as_str)
                .unwrap_or("");
            roots.push(join(dir, source));
            if let Some(name) = maturin.get("module-name").and_then(toml::Value::as_str) {
                native.push(name.to_string());
            }
        }
        if let Some(st) = sub(tool, "setuptools") {
            // `[tool.setuptools.packages.find]` parses as `packages` holding a `find` table.
            let find = sub(&st, "packages").and_then(|p| sub(&p, "find"));
            let pkg_dir = sub(&st, "package-dir");
            let packages = st.get("packages");
            if find.is_some()
                || pkg_dir.is_some()
                || packages.is_some()
                || st.contains_key("py-modules")
            {
                declared = true;
                if let Some(map) = &pkg_dir {
                    for (key, value) in map {
                        let path = value.as_str().unwrap_or("");
                        // `"" = "src"` roots at src; `"pkg" = "lib/impl"` renames a package,
                        // approximated by the directory above it.
                        roots.push(join(dir, if key.is_empty() { path } else { parent(path) }));
                    }
                }
                let wheres = find
                    .as_ref()
                    .map(|f| strs(f.get("where")))
                    .unwrap_or_default();
                roots.extend(wheres.iter().map(|w| join(dir, w)));
                let names_packages =
                    !strs(packages).is_empty() || !strs(st.get("py-modules")).is_empty();
                if wheres.is_empty() && (find.is_some() || names_packages) && pkg_dir.is_none() {
                    roots.push(dir.to_string());
                }
            }
        }
        let wheel = tool
            .get("hatch")
            .and_then(toml::Value::as_table)
            .and_then(|h| sub(h, "build"))
            .and_then(|b| sub(&b, "targets"))
            .and_then(|t| sub(&t, "wheel"));
        if let Some(wheel) = wheel {
            let packages = strs(wheel.get("packages"));
            let sources = strs(wheel.get("sources"));
            if !packages.is_empty() || !sources.is_empty() {
                declared = true;
                roots.extend(packages.iter().map(|p| join(dir, parent(p))));
                roots.extend(sources.iter().map(|s| join(dir, s)));
            }
        }
        if let Some(poetry) = sub(tool, "poetry") {
            if let Some(list) = poetry.get("packages").and_then(toml::Value::as_array) {
                declared = true;
                for entry in list.iter().filter_map(toml::Value::as_table) {
                    let from = entry
                        .get("from")
                        .and_then(toml::Value::as_str)
                        .unwrap_or("");
                    roots.push(join(dir, from));
                }
            }
        }
    }
    if let Some(options) = cfg.and_then(|c| c.get("options")) {
        if let Some(spec) = options.get("package_dir") {
            declared = true;
            for line in spec.lines() {
                if let Some((key, value)) = line.split_once('=') {
                    let value = value.trim();
                    roots.push(join(
                        dir,
                        if key.trim().is_empty() {
                            value
                        } else {
                            parent(value)
                        },
                    ));
                }
            }
        }
    }
    if let Some(find) = cfg.and_then(|c| c.get("options.packages.find")) {
        declared = true;
        roots.push(join(dir, find.get("where").map_or("", |w| w.trim())));
    }

    if !declared {
        let src = join(dir, "src");
        roots.push(if has_py(&src) { src } else { dir.to_string() });
    }
    let mut seen = BTreeSet::new();
    roots.retain(|r| seen.insert(r.clone()));
    (roots, native)
}

/// A minimal `setup.cfg` reader: `[section]`, `key = value`, indented continuation lines.
fn ini(text: &str) -> Ini {
    let mut out: Ini = BTreeMap::new();
    let mut section = String::new();
    let mut key = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if line.starts_with(char::is_whitespace) && !key.is_empty() {
            let entry = out.entry(section.clone()).or_default().entry(key.clone());
            let value = entry.or_default();
            value.push('\n');
            value.push_str(trimmed);
        } else if let Some(name) = trimmed.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            section = name.trim().to_string();
            key.clear();
        } else if let Some((k, v)) = trimmed.split_once(['=', ':']) {
            key = k.trim().to_string();
            out.entry(section.clone())
                .or_default()
                .insert(key.clone(), v.trim().to_string());
        }
    }
    out
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn dir_of(path: &str) -> String {
    path.rsplit_once('/')
        .map_or(String::new(), |(d, _)| d.to_string())
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

/// `rel` under `dir`, with `.` segments dropped; both repository-relative.
fn join(dir: &str, rel: &str) -> String {
    dir.split('/')
        .chain(rel.split('/'))
        .filter(|p| !p.is_empty() && *p != ".")
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(files: &[(&str, &str)]) -> Vec<PyProject> {
        let list: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
        let map: BTreeMap<String, String> = files
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect();
        discover(&list, &|p| map.get(p).cloned())
    }

    fn roots(files: &[(&str, &str)]) -> Vec<String> {
        found(files)[0].import_roots.clone()
    }

    #[test]
    fn src_layout_and_flat_layout() {
        let proj = "[project]\nname = \"p\"\n";
        assert_eq!(
            roots(&[("pyproject.toml", proj), ("src/p/__init__.py", "")]),
            ["src"]
        );
        assert_eq!(
            roots(&[("pyproject.toml", proj), ("p/__init__.py", "")]),
            [""]
        );
    }

    #[test]
    fn maturin_mixed_project_uses_python_source_and_names_the_native_module() {
        let p = found(&[
            (
                "sdk/pyproject.toml",
                "[project]\nname = \"lq\"\n[tool.maturin]\npython-source = \"python\"\nmodule-name = \"lq._native\"\n",
            ),
            ("sdk/python/lq/__init__.py", ""),
        ]);
        assert_eq!(p[0].root, "sdk");
        assert_eq!(p[0].import_roots, ["sdk/python"]);
        assert_eq!(p[0].native_modules, ["lq._native"]);
    }

    #[test]
    fn setuptools_options() {
        let head = "[project]\nname = \"p\"\n";
        let r = |extra: &str| roots(&[("pyproject.toml", &format!("{head}{extra}"))]);
        assert_eq!(
            r("[tool.setuptools]\npackages = []\n"),
            Vec::<String>::new()
        );
        assert_eq!(r("[tool.setuptools]\npackages = [\"p\"]\n"), [""]);
        assert_eq!(
            r("[tool.setuptools.package-dir]\n\"\" = \"lib\"\n"),
            ["lib"]
        );
        assert_eq!(
            r("[tool.setuptools.packages.find]\nwhere = [\"a\", \"b\"]\n"),
            ["a", "b"]
        );
        assert_eq!(
            r("[tool.setuptools.packages.find]\ninclude = [\"p*\"]\n"),
            [""]
        );
    }

    #[test]
    fn hatch_and_poetry() {
        let head = "[project]\nname = \"p\"\n";
        let hatch = format!("{head}[tool.hatch.build.targets.wheel]\npackages = [\"src/p\"]\n");
        assert_eq!(roots(&[("pyproject.toml", &hatch)]), ["src"]);
        let poetry =
            "[tool.poetry]\nname = \"p\"\npackages = [{ include = \"p\", from = \"lib\" }]\n";
        assert_eq!(roots(&[("pyproject.toml", poetry)]), ["lib"]);
    }

    #[test]
    fn setup_cfg_and_setup_py_only_projects() {
        let cfg = "[metadata]\nname = named\n[options]\npackage_dir =\n    = src\n";
        let p = found(&[("a/setup.cfg", cfg), ("a/setup.py", ""), ("b/setup.py", "")]);
        let by: BTreeMap<_, _> = p.iter().map(|p| (p.root.as_str(), p)).collect();
        assert_eq!(by["a"].name, "named");
        assert_eq!(by["a"].import_roots, ["a/src"]);
        assert_eq!(by["b"].name, "b");
        assert_eq!(by["b"].import_roots, ["b"]);
    }

    #[test]
    fn tool_only_pyproject_is_not_a_project_and_owner_is_deepest() {
        let p = found(&[
            ("pyproject.toml", "[tool.pytest.ini_options]\n"),
            ("a/pyproject.toml", "[project]\nname = \"a\"\n"),
            ("a/b/pyproject.toml", "[project]\nname = \"b\"\n"),
        ]);
        assert_eq!(p.len(), 2);
        assert_eq!(owner(&p, "a/b/x.py").unwrap().name, "b");
        assert_eq!(owner(&p, "a/x.py").unwrap().name, "a");
        assert!(owner(&p, "x.py").is_none());
    }
}

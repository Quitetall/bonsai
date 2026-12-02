//! `tsconfig.json` (and `jsconfig.json`): the options that steer module resolution.
//!
//! The files are JSON with comments and trailing commas, so they are cleaned by [`strip_jsonc`]
//! and then read as JSON. `extends` chains are followed inside the repository (a relative
//! path, or the name of a repository package, `tsconfig.json` when it names a package alone);
//! one that leaves the repository (`@tsconfig/node20`) contributes nothing. Child options win
//! over parent options, and an array `extends` lets later entries win over earlier ones.
//! `baseUrl`, `rootDir` and `outDir` are resolved against the file that wrote them; `paths`
//! against `baseUrl` when one is in force, else against the file that wrote `paths`. `include`,
//! `exclude`, `files` and `references` are not read: the owner of a source file is the nearest
//! `tsconfig.json` above it.

use super::packages::join_path;
use serde_json::Value;

/// One `paths` alias: `"@app/*": ["src/*"]` with the targets made repository-relative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathAlias {
    /// The pattern, with at most one `*`.
    pub pattern: String,
    /// Repository-relative target patterns, in order.
    pub targets: Vec<String>,
}

/// The module-resolution options of one `tsconfig.json`, `extends` chain folded in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TsConfig {
    /// Repository-relative path of the file.
    pub path: String,
    /// The configs it extends, nearest first, as repository-relative paths.
    pub extends: Vec<String>,
    /// `compilerOptions.baseUrl`, repository-relative (`""` is the repository root).
    pub base_url: Option<String>,
    /// `compilerOptions.paths`.
    pub paths: Vec<PathAlias>,
    /// `compilerOptions.rootDir`, repository-relative.
    pub root_dir: Option<String>,
    /// `compilerOptions.outDir`, repository-relative.
    pub out_dir: Option<String>,
}

/// `paths` as written (pattern, targets) and the directory of the file that wrote it.
type RawPaths = (Vec<(String, Vec<String>)>, String);

/// Options as written, before `paths` is anchored.
#[derive(Default, Clone)]
struct Raw {
    base_url: Option<String>,
    /// Patterns and targets as written, with the directory of the file that wrote them.
    paths: Option<RawPaths>,
    root_dir: Option<String>,
    out_dir: Option<String>,
    extends: Vec<String>,
}

/// Looks a repository package up by name and returns its directory.
pub type PackageDir<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Loads `path` with its `extends` chain. `None` when the file is unreadable or not JSON.
pub fn load(
    path: &str,
    read: &dyn Fn(&str) -> Option<String>,
    package_dir: PackageDir<'_>,
) -> Option<TsConfig> {
    let raw = load_raw(path, read, package_dir, 0)?;
    let paths = match &raw.paths {
        Some((list, defined_in)) => {
            let anchor = raw.base_url.as_deref().unwrap_or(defined_in);
            list.iter()
                .map(|(pattern, targets)| PathAlias {
                    pattern: pattern.clone(),
                    targets: targets
                        .iter()
                        .filter_map(|t| join_path(anchor, t))
                        .collect(),
                })
                .collect()
        }
        None => Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    let mut extends = raw.extends;
    extends.retain(|e| seen.insert(e.clone()));
    Some(TsConfig {
        path: path.to_string(),
        extends,
        base_url: raw.base_url,
        paths,
        root_dir: raw.root_dir,
        out_dir: raw.out_dir,
    })
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

fn load_raw(
    path: &str,
    read: &dyn Fn(&str) -> Option<String>,
    package_dir: PackageDir<'_>,
    depth: usize,
) -> Option<Raw> {
    let text = read(path)?;
    let json: Value = serde_json::from_str(&strip_jsonc(&text)).ok()?;
    let dir = dir_of(path);
    let mut raw = Raw::default();
    // A cycle or a runaway chain stops here instead of recursing forever.
    if depth < 16 {
        let parents: Vec<&str> = match json.get("extends") {
            Some(Value::String(s)) => vec![s.as_str()],
            Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        for spec in parents {
            let Some(parent_path) = resolve_extends(dir, spec, read, package_dir) else {
                continue;
            };
            if let Some(parent) = load_raw(&parent_path, read, package_dir, depth + 1) {
                raw.extends.push(parent_path);
                raw.extends.extend(parent.extends.clone());
                raw.base_url = parent.base_url.or(raw.base_url);
                raw.paths = parent.paths.or(raw.paths);
                raw.root_dir = parent.root_dir.or(raw.root_dir);
                raw.out_dir = parent.out_dir.or(raw.out_dir);
            }
        }
    }
    let options = json.get("compilerOptions");
    let dir_option = |key: &str| {
        options
            .and_then(|o| o.get(key))
            .and_then(Value::as_str)
            .and_then(|s| join_path(dir, s))
    };
    raw.base_url = dir_option("baseUrl").or(raw.base_url);
    raw.root_dir = dir_option("rootDir").or(raw.root_dir);
    raw.out_dir = dir_option("outDir").or(raw.out_dir);
    if let Some(map) = options
        .and_then(|o| o.get("paths"))
        .and_then(Value::as_object)
    {
        let list = map
            .iter()
            .map(|(pattern, targets)| {
                let targets = targets
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                (pattern.clone(), targets)
            })
            .collect();
        raw.paths = Some((list, dir.to_string()));
    }
    Some(raw)
}

/// The repository file an `extends` entry names, if it names one.
fn resolve_extends(
    dir: &str,
    spec: &str,
    read: &dyn Fn(&str) -> Option<String>,
    package_dir: PackageDir<'_>,
) -> Option<String> {
    let candidates: Vec<String> = if spec.starts_with('.') || spec.starts_with('/') {
        let base = join_path(dir, spec)?;
        vec![
            base.clone(),
            format!("{base}.json"),
            format!("{base}/tsconfig.json"),
        ]
    } else {
        let split = if spec.starts_with('@') { 2 } else { 1 };
        let mut parts = spec.splitn(split + 1, '/');
        let name: Vec<&str> = parts.by_ref().take(split).collect();
        let rest = parts.next().unwrap_or("");
        let root = package_dir(&name.join("/"))?;
        let base = if rest.is_empty() {
            join_path(&root, "tsconfig.json")?
        } else {
            join_path(&root, rest)?
        };
        vec![base.clone(), format!("{base}.json")]
    };
    candidates
        .into_iter()
        .find(|c| c.ends_with(".json") && read(c).is_some())
}

/// Removes comments and trailing commas from JSON-with-comments, leaving strings untouched.
pub fn strip_jsonc(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut prev = ' ';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
                out.push(' ');
            }
            (',', _) => {
                // A comma directly before `}` or `]` (whitespace and comments aside) is
                // trailing: hold it back and decide when the next significant char arrives.
                let mut ahead = chars.clone();
                let mut next = None;
                while let Some(n) = ahead.next() {
                    match n {
                        c if c.is_whitespace() => {}
                        '/' if matches!(ahead.peek(), Some('/') | Some('*')) => {
                            if ahead.next() == Some('/') {
                                for n in ahead.by_ref() {
                                    if n == '\n' {
                                        break;
                                    }
                                }
                            } else {
                                let mut prev = ' ';
                                for n in ahead.by_ref() {
                                    if prev == '*' && n == '/' {
                                        break;
                                    }
                                    prev = n;
                                }
                            }
                        }
                        other => {
                            next = Some(other);
                            break;
                        }
                    }
                }
                if !matches!(next, Some('}') | Some(']')) {
                    out.push(',');
                }
            }
            _ => out.push(c),
        }
    }
    out
}

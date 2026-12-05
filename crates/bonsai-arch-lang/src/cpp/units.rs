//! Build units: what a C/C++ file is compiled by, and with which search paths.
//!
//! Three sources, in decreasing authority:
//! 1. `compile_commands.json` anywhere in the repository. Each entry gives one source file its
//!    own flags: `-I`, `-isystem`, `-iquote` directories and `-D` defines (MSVC `/I` and `/D`
//!    too). Paths are read from `arguments` or from `command` (split like a shell would), made
//!    absolute against the entry's `directory`, then turned repository-relative; a path that
//!    lands outside the repository is dropped.
//! 2. `CMakeLists.txt` directories. Nothing is evaluated: the file is tokenized into commands
//!    and the literal ones are read: `project(name)`, `add_library`/`add_executable` target
//!    names, and the paths of `include_directories` / `target_include_directories`.
//!    `${CMAKE_CURRENT_SOURCE_DIR}`, `${CMAKE_CURRENT_LIST_DIR}`, `${PROJECT_SOURCE_DIR}`,
//!    `${CMAKE_SOURCE_DIR}`, `${<project>_SOURCE_DIR}` and `$<BUILD_INTERFACE:path>` are
//!    understood; any other variable or generator expression drops that path. A unit covers
//!    its directory and everything below it, and its include directories apply to all of
//!    those files (an over-approximation of per-target scoping).
//! 3. Plain directories, only when the repository has no `compile_commands.json` and no
//!    `CMakeLists.txt` at all: each directory holding C/C++ files is its own unit.

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What kind of file defines a build unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UnitKind {
    /// A `compile_commands.json`.
    CompileCommands,
    /// A directory with a `CMakeLists.txt`.
    CMake,
    /// A directory of sources and nothing declaring how it is built.
    Directory,
}

/// Whether a CMake target is a library or an executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    /// `add_library`.
    Library,
    /// `add_executable`.
    Executable,
}

/// A target declared by `add_library` or `add_executable`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmakeTarget {
    /// The target name as written (it may be an unexpanded `${VAR}`).
    pub name: String,
    /// Library or executable.
    pub kind: TargetKind,
}

/// An include directory a CMake file names literally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmakeInclude {
    /// The target of `target_include_directories`; `None` for `include_directories`.
    pub target: Option<String>,
    /// The directory, repository-relative.
    pub dir: String,
    /// Declared `SYSTEM`.
    pub system: bool,
    /// Declared `PUBLIC` or `INTERFACE` on a target, so linking the target passes it on to
    /// its users; the only kind the include fallback pools across the repository.
    pub exported: bool,
}

/// One build unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildUnit {
    /// What defines it.
    pub kind: UnitKind,
    /// Its directory, `""` at the repository root.
    pub dir: String,
    /// The CMake `project()` name, else the directory's name (`compile_commands` for a
    /// database at the root).
    pub name: String,
    /// The defining file: `CMakeLists.txt` or `compile_commands.json`; `None` for a plain
    /// directory.
    pub manifest: Option<String>,
    /// CMake targets, in declaration order.
    pub targets: Vec<CmakeTarget>,
    /// CMake include directories, in declaration order.
    pub include_dirs: Vec<CmakeInclude>,
    /// For a compilation database, the repository files it compiles.
    pub files: Vec<String>,
}

/// The search paths and defines one file is compiled with. Directories are repository-relative.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flags {
    /// `-iquote`: searched for `"x"` includes only.
    pub iquote: Vec<String>,
    /// `-I` (and CMake include directories): searched for both forms.
    pub include: Vec<String>,
    /// `-isystem` and `-idirafter`: searched after `-I`, for both forms.
    pub system: Vec<String>,
    /// `-D` definitions as written (`NAME` or `NAME=value`).
    pub defines: Vec<String>,
    /// The platform the compiler and target flags imply, when they settle it.
    pub platform: Option<super::platform::Platform>,
}

/// Turns absolute paths into repository-relative ones.
pub struct Rel {
    roots: Vec<PathBuf>,
}

impl Rel {
    /// For a repository at `root` (also tried canonicalized, for symlinked checkouts).
    pub fn new(root: &Path) -> Self {
        let mut roots = vec![root.to_path_buf()];
        if let Ok(canonical) = root.canonicalize() {
            if canonical != root {
                roots.push(canonical);
            }
        }
        Rel { roots }
    }

    /// The repository-relative form of an absolute `path`; `None` when it is outside.
    pub fn to_repo(&self, path: &str) -> Option<String> {
        self.roots
            .iter()
            .find_map(|r| Path::new(path).strip_prefix(r).ok())
            .and_then(|p| p.to_str())
            .and_then(normalize)
    }
}

/// `path` with `.` dropped and `..` applied; `None` when it climbs above the start.
pub fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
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

/// `dir` joined with `rel`, normalized.
pub fn join(dir: &str, rel: &str) -> Option<String> {
    if dir.is_empty() {
        normalize(rel)
    } else {
        normalize(&format!("{dir}/{rel}"))
    }
}

fn dir_name(dir: &str) -> &str {
    dir.rsplit('/').next().unwrap_or(dir)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Splits a command line like a POSIX shell: whitespace separates, quotes group, a backslash
/// escapes the next character.
fn shell_split(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') | (None, '\\') => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                    in_word = true;
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            (None, c) => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    out
}

/// The flags in a compiler argument list; directories are resolved by `resolve`.
fn parse_flags(args: &[String], resolve: &dyn Fn(&str) -> Option<String>) -> Flags {
    let mut flags = Flags {
        platform: super::platform::Platform::infer(args),
        ..Flags::default()
    };
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let table: [(&str, u8); 7] = [
            ("-isystem", 1),
            ("-idirafter", 1),
            ("-iquote", 2),
            ("-I", 3),
            ("/I", 3),
            ("-D", 4),
            ("/D", 4),
        ];
        let hit = table.iter().find(|(p, _)| arg.starts_with(p));
        if let Some((prefix, slot)) = hit {
            let rest = &arg[prefix.len()..];
            let value = if rest.is_empty() {
                i += 1;
                args.get(i).map(String::as_str)
            } else {
                Some(rest)
            };
            if let Some(value) = value {
                match slot {
                    4 => flags.defines.push(value.to_string()),
                    _ => {
                        if let Some(dir) = resolve(value) {
                            match slot {
                                1 => flags.system.push(dir),
                                2 => flags.iquote.push(dir),
                                _ => flags.include.push(dir),
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    flags
}

/// Reads one `compile_commands.json` at `manifest`: the unit and each compiled file's flags.
pub fn compile_commands(
    manifest: &str,
    text: &str,
    rel: &Rel,
) -> Option<(BuildUnit, BTreeMap<String, Flags>)> {
    let entries = serde_json::from_str::<Value>(text).ok()?;
    let base = parent(manifest);
    let mut per_file = BTreeMap::new();
    for entry in entries.as_array()? {
        let directory = entry.get("directory").and_then(Value::as_str).unwrap_or("");
        // Absolute `path` stays absolute for `to_repo`; a relative one hangs off `directory`.
        let locate = |path: &str| -> Option<String> {
            if path.starts_with('/') {
                return rel.to_repo(path);
            }
            if directory.starts_with('/') {
                return rel.to_repo(&format!("{directory}/{path}"));
            }
            join(&join(base, directory)?, path)
        };
        let Some(file) = entry.get("file").and_then(Value::as_str).and_then(&locate) else {
            continue;
        };
        let args: Vec<String> = match (entry.get("arguments"), entry.get("command")) {
            (Some(Value::Array(a)), _) => a
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect(),
            (_, Some(Value::String(c))) => shell_split(c),
            _ => continue,
        };
        per_file.insert(file, parse_flags(&args, &locate));
    }
    let unit = BuildUnit {
        kind: UnitKind::CompileCommands,
        dir: base.to_string(),
        name: if base.is_empty() {
            "compile_commands".into()
        } else {
            dir_name(base).to_string()
        },
        manifest: Some(manifest.to_string()),
        targets: Vec::new(),
        include_dirs: Vec::new(),
        files: per_file.keys().cloned().collect(),
    };
    Some((unit, per_file))
}

/// One CMake command: lowercase name and its arguments, quotes removed.
type Command = (String, Vec<String>);

/// The commands of a `CMakeLists.txt`. Comments are dropped, quoted arguments keep their
/// spaces, anything that is not `name(args)` is skipped.
fn commands(text: &str) -> Vec<Command> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if !(c.is_ascii_alphanumeric() || c == '_') {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
            i += 1;
        }
        let name: String = chars[start..i].iter().collect::<String>().to_lowercase();
        let mut j = i;
        while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
            j += 1;
        }
        if chars.get(j) != Some(&'(') {
            continue;
        }
        let (args, end) = arguments(&chars, j + 1);
        out.push((name, args));
        i = end;
    }
    out
}

/// The arguments from just after `(` to the matching `)`; returns them and the next index.
fn arguments(chars: &[char], mut i: usize) -> (Vec<String>, usize) {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut depth = 0usize;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '"' => {
                has = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                    }
                    cur.push(chars[i]);
                    i += 1;
                }
            }
            '(' => {
                depth += 1;
                cur.push(c);
                has = true;
            }
            ')' if depth == 0 => {
                if has {
                    args.push(cur);
                }
                return (args, i + 1);
            }
            ')' => {
                depth -= 1;
                cur.push(c);
            }
            c if c.is_whitespace() => {
                if has {
                    args.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
        i += 1;
    }
    (args, i)
}

/// CMake variables that name a repository directory.
#[derive(Debug, Default)]
pub struct CmakeVars {
    /// Directory of the shallowest `CMakeLists.txt`.
    pub top: String,
    /// `project()` name to its directory.
    pub projects: BTreeMap<String, String>,
}

/// Parsed but not yet evaluated CMake files, by manifest path.
pub struct CmakeFiles(Vec<(String, Vec<Command>)>);

impl CmakeFiles {
    /// Tokenizes every `(manifest, text)`.
    pub fn parse(files: Vec<(String, String)>) -> Self {
        CmakeFiles(
            files
                .into_iter()
                .map(|(manifest, text)| (manifest, commands(&text)))
                .collect(),
        )
    }

    /// The variables the files define: top directory and project directories.
    pub fn vars(&self) -> CmakeVars {
        let mut vars = CmakeVars::default();
        let mut top: Option<&str> = None;
        for (manifest, cmds) in &self.0 {
            let dir = parent(manifest);
            if top.is_none_or(|t| dir.len() < t.len()) {
                top = Some(dir);
            }
            for (name, args) in cmds {
                if name == "project" {
                    if let Some(p) = args.first() {
                        vars.projects.entry(p.clone()).or_insert(dir.to_string());
                    }
                }
            }
        }
        vars.top = top.unwrap_or("").to_string();
        vars
    }

    /// One unit per file.
    pub fn units(&self, vars: &CmakeVars, rel: &Rel) -> Vec<BuildUnit> {
        let project_dirs: Vec<&str> = vars.projects.values().map(String::as_str).collect();
        self.0
            .iter()
            .map(|(manifest, cmds)| {
                let dir = parent(manifest);
                // PROJECT_SOURCE_DIR: the nearest enclosing directory with a project().
                let project_dir = project_dirs
                    .iter()
                    .filter(|p| p.is_empty() || dir == **p || dir.starts_with(&format!("{p}/")))
                    .max_by_key(|p| p.len())
                    .copied()
                    .unwrap_or(vars.top.as_str());
                unit(manifest, dir, project_dir, cmds, vars, rel)
            })
            .collect()
    }
}

fn unit(
    manifest: &str,
    dir: &str,
    project_dir: &str,
    cmds: &[Command],
    vars: &CmakeVars,
    rel: &Rel,
) -> BuildUnit {
    let mut unit = BuildUnit {
        kind: UnitKind::CMake,
        dir: dir.to_string(),
        name: if dir.is_empty() {
            "root".into()
        } else {
            dir_name(dir).to_string()
        },
        manifest: Some(manifest.to_string()),
        targets: Vec::new(),
        include_dirs: Vec::new(),
        files: Vec::new(),
    };
    let path_of = |arg: &str| -> Option<String> {
        let mut text = arg.to_string();
        // `$<BUILD_INTERFACE:x>` is x; any other generator expression names nothing literal.
        if let Some(inner) = text
            .strip_prefix("$<BUILD_INTERFACE:")
            .and_then(|t| t.strip_suffix('>'))
        {
            text = inner.to_string();
        }
        let subs = [
            ("${CMAKE_CURRENT_SOURCE_DIR}", dir),
            ("${CMAKE_CURRENT_LIST_DIR}", dir),
            ("${PROJECT_SOURCE_DIR}", project_dir),
            ("${CMAKE_SOURCE_DIR}", vars.top.as_str()),
        ];
        let before = text.clone();
        for (var, value) in subs {
            text = text.replace(var, if value.is_empty() { "." } else { value });
        }
        for (name, pdir) in &vars.projects {
            let var = format!("${{{name}_SOURCE_DIR}}");
            text = text.replace(&var, if pdir.is_empty() { "." } else { pdir });
        }
        let substituted = text != before;
        if text.contains('$') || text.is_empty() {
            return None;
        }
        if text.starts_with('/') {
            return rel.to_repo(&text);
        }
        // A substituted variable already names a repository path; a written one hangs off `dir`.
        if substituted {
            normalize(&text)
        } else {
            join(dir, &text)
        }
    };
    for (name, args) in cmds {
        match name.as_str() {
            "project" => {
                if let Some(p) = args.first() {
                    unit.name = p.clone();
                }
            }
            "add_library" | "add_executable" => {
                if let Some(t) = args.first() {
                    let kind = if name == "add_library" {
                        TargetKind::Library
                    } else {
                        TargetKind::Executable
                    };
                    unit.targets.push(CmakeTarget {
                        name: t.clone(),
                        kind,
                    });
                }
            }
            "include_directories" | "target_include_directories" => {
                let is_target = name == "target_include_directories";
                let target = is_target.then(|| args.first().cloned()).flatten();
                let mut system = false;
                let mut exported = false;
                for arg in args.iter().skip(usize::from(is_target)) {
                    match arg.as_str() {
                        "SYSTEM" => system = true,
                        "PUBLIC" | "INTERFACE" => exported = is_target,
                        "PRIVATE" => exported = false,
                        "BEFORE" | "AFTER" => {}
                        a => {
                            if let Some(dir) = path_of(a) {
                                unit.include_dirs.push(CmakeInclude {
                                    target: target.clone(),
                                    dir,
                                    system,
                                    exported,
                                });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    unit
}

//! The plan of a file move: every precondition, each a typed refusal, and the facts the
//! edit producers need. Planning reads the model and touches nothing.

use crate::error::Precondition;
use bonsai_arch_lang::python::packages as pypackages;
use bonsai_arch_lang::rust::packages as rspackages;
use bonsai_arch_lang::{FileRole, Visibility};
use bonsai_arch_model::RepoModel;
use std::path::Path;

/// Move one source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveOp {
    /// Repository-relative source path.
    pub from: String,
    /// Repository-relative destination path.
    pub to: String,
}

/// Knobs that relax a precondition.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlanOptions {
    /// Allow moving a module that is public API of its library crate.
    pub allow_api_change: bool,
}

/// The language of the moved file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// A `.rs` file.
    Rust,
    /// A `.py` file.
    Python,
    /// A `.ts .tsx .mts .cts .js .jsx .mjs .cjs` file.
    TypeScript,
}

impl Language {
    /// The key used in `[refactor] lsp.<lang>`.
    pub fn key(self) -> &'static str {
        match self {
            Language::Rust => "rust",
            Language::Python => "python",
            Language::TypeScript => "typescript",
        }
    }

    /// The name shown to people.
    pub fn name(self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::Python => "Python",
            Language::TypeScript => "TypeScript/JavaScript",
        }
    }
}

/// What a Rust move needs to know.
#[derive(Debug, Clone)]
pub struct RustMove {
    /// Index of the package in the Rust project.
    pub package_index: usize,
    /// Crate-root file of the target the module belongs to.
    pub target_root: String,
    /// Module path from the crate root before the move.
    pub old_path: Vec<String>,
    /// Module path after the move.
    pub new_path: Vec<String>,
    /// File declaring `mod x;` now.
    pub old_parent_file: String,
    /// File that will declare it.
    pub new_parent_file: String,
    /// The target is the package's library: other targets reach it by its name.
    pub is_lib: bool,
    /// The library's crate name (underscored), as other targets write it.
    pub lib_name: Option<String>,
}

/// What a Python move needs to know.
#[derive(Debug, Clone)]
pub struct PythonMove {
    /// Dotted module name parts before the move.
    pub old_module: Vec<String>,
    /// Dotted module name parts after the move.
    pub new_module: Vec<String>,
}

/// A move that passed every precondition.
#[derive(Debug, Clone)]
pub struct Plan {
    /// The move.
    pub op: MoveOp,
    /// Its language.
    pub language: Language,
    /// The package (Cargo package or Python project) both ends are in.
    pub package: String,
    /// The package directory, `""` at the repository root.
    pub package_root: String,
    /// Rust specifics.
    pub rust: Option<RustMove>,
    /// Python specifics.
    pub python: Option<PythonMove>,
    /// TypeScript/JavaScript specifics.
    pub typescript: Option<crate::plan_ts::TsMove>,
    /// Things the user should know that did not stop the move.
    pub warnings: Vec<String>,
}

/// Normalizes a user path to repository-relative `/` form.
pub fn clean_rel(root: &Path, raw: &str) -> Result<String, Precondition> {
    let bad = || Precondition::BadPath(raw.to_string());
    let p = Path::new(raw);
    let rel = if p.is_absolute() {
        let canon_root = root.canonicalize().map_err(|_| bad())?;
        let parent = p.parent().ok_or_else(bad)?;
        let name = p.file_name().ok_or_else(bad)?;
        let canon = parent.canonicalize().map_err(|_| bad())?.join(name);
        canon
            .strip_prefix(&canon_root)
            .map_err(|_| bad())?
            .to_path_buf()
    } else {
        p.to_path_buf()
    };
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(s) => parts.push(s.to_str().ok_or_else(bad)?.to_string()),
            std::path::Component::CurDir => {}
            _ => return Err(bad()),
        }
    }
    if parts.is_empty() {
        return Err(bad());
    }
    Ok(parts.join("/"))
}

/// Checks every precondition of `op` against `model`.
pub fn plan(model: &RepoModel, op: &MoveOp, options: &PlanOptions) -> Result<Plan, Precondition> {
    if op.from == op.to {
        return Err(Precondition::NoOp);
    }
    if !model.files.contains(&op.from) {
        return Err(Precondition::SourceMissing(op.from.clone()));
    }
    let language = match (ext(&op.from), ext(&op.to)) {
        ("rs", "rs") => Language::Rust,
        ("py", "py") => Language::Python,
        (a, b) if crate::plan_ts::is_script_ext(a) => {
            if a != b {
                return Err(Precondition::ExtensionChange {
                    from: op.from.clone(),
                    to: op.to.clone(),
                });
            }
            Language::TypeScript
        }
        _ => return Err(Precondition::UnsupportedLanguage(op.from.clone())),
    };
    if model.files.contains(&op.to) || model.root.join(&op.to).exists() {
        return Err(Precondition::DestinationExists(op.to.clone()));
    }
    match language {
        Language::Rust => crate::plan_rust::plan(model, op, options),
        Language::Python => plan_python(model, op),
        Language::TypeScript => crate::plan_ts::plan(model, op),
    }
}

/// The extension of a path's file name, `""` when it has none.
pub(crate) fn ext(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or("", |(_, e)| e)
}

/// The path's last component without its extension.
pub(crate) fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// The directory of `path`, `""` at the root.
pub(crate) fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// A directory that holds no production code of a package.
pub(crate) fn non_source_dir(component: &str) -> bool {
    matches!(component, "tests" | "test" | "benches" | "examples")
}

/// Refuses a destination under `tests/`, `benches/`, `examples/` (relative to the package).
pub(crate) fn check_dest_role(
    from_role: FileRole,
    package_root: &str,
    to: &str,
) -> Result<(), Precondition> {
    let rel = if package_root.is_empty() {
        to
    } else {
        to.strip_prefix(&format!("{package_root}/")).unwrap_or(to)
    };
    let mut dirs = rel.split('/').collect::<Vec<_>>();
    dirs.pop();
    if let Some(d) = dirs.iter().find(|d| non_source_dir(d)) {
        return Err(Precondition::RoleChange {
            from: from_role,
            why: format!("the destination is under `{d}/`"),
        });
    }
    Ok(())
}

/// A module file name must be a plain identifier.
pub(crate) fn valid_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn plan_python(model: &RepoModel, op: &MoveOp) -> Result<Plan, Precondition> {
    let py = model.python();
    let file = py
        .files
        .get(&op.from)
        .ok_or_else(|| Precondition::SourceMissing(op.from.clone()))?;
    let project = file
        .project
        .map(|i| &py.projects[i])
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
    let dest_project = pypackages::owner(&py.projects, &op.to);
    if dest_project.map(|p| &p.manifest) != Some(&project.manifest) {
        return Err(Precondition::CrossPackage {
            from: project.name.clone(),
            to: dest_project.map_or("(none)".to_string(), |p| p.name.clone()),
        });
    }
    let name = stem(&op.to);
    if name == "__init__" || stem(&op.from) == "__init__" {
        return Err(Precondition::UnsupportedModule(
            "`__init__.py` is the package itself, not a movable module".to_string(),
        ));
    }
    if !valid_ident(name) {
        return Err(Precondition::BadModuleName(op.to.clone()));
    }
    let base = op.to.rsplit('/').next().unwrap_or(&op.to);
    if base.starts_with("test_") || base.ends_with("_test.py") || base == "conftest.py" {
        return Err(Precondition::RoleChange {
            from: file.role,
            why: "the destination name is a test file's".to_string(),
        });
    }
    check_dest_role(file.role, &project.root, &op.to)?;
    let root = &file.module.root;
    let inside = root.is_empty() || op.to.starts_with(&format!("{root}/"));
    if !inside || !project.import_roots.contains(root) {
        return Err(Precondition::OutsideSourceRoots(op.to.clone()));
    }
    let dest_dir = parent(&op.to);
    let src_dir = parent(&op.from);
    let has_init = |dir: &str| model.files.contains(&format!("{dir}/__init__.py"));
    if dest_dir != root && has_init(src_dir) && !has_init(dest_dir) {
        return Err(Precondition::ParentModuleMissing(dest_dir.to_string()));
    }
    let rel = if root.is_empty() {
        op.to.as_str()
    } else {
        &op.to[root.len() + 1..]
    };
    let mut new_module: Vec<String> = parent(rel)
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    new_module.push(name.to_string());
    Ok(Plan {
        op: op.clone(),
        language: Language::Python,
        package: project.name.clone(),
        package_root: project.root.clone(),
        rust: None,
        python: Some(PythonMove {
            old_module: file.module.parts.clone(),
            new_module,
        }),
        typescript: None,
        warnings: Vec::new(),
    })
}

/// True when the module is declared with a visibility whose meaning depends on its parent.
pub(crate) fn is_restricted(v: Visibility) -> bool {
    v == Visibility::Restricted
}

/// The Cargo package owning `file`, by deepest directory.
pub(crate) fn rust_owner<'a>(
    packages: &'a [rspackages::Package],
    file: &str,
) -> Option<(usize, &'a rspackages::Package)> {
    packages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.contains(file))
        .max_by_key(|(_, p)| p.root.len())
}

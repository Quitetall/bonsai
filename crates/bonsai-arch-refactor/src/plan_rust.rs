//! Planning a Rust module move: the module tree decides what is movable and where it lands.

use crate::error::Precondition;
use crate::plan::{
    check_dest_role, is_restricted, parent, rust_owner, stem, valid_ident, Language, MoveOp, Plan,
    PlanOptions, RustMove,
};
use bonsai_arch_lang::rust::modules::{Module, ModuleTree};
use bonsai_arch_lang::{FileRole, Visibility};
use bonsai_arch_model::RepoModel;

/// The directory that holds a module's child files.
pub(crate) fn owned_dir(m: &Module) -> String {
    let dir = parent(&m.file);
    if m.path.is_empty() || m.file.ends_with("/mod.rs") || m.file == "mod.rs" {
        dir.to_string()
    } else if dir.is_empty() {
        stem(&m.file).to_string()
    } else {
        format!("{dir}/{}", stem(&m.file))
    }
}

/// `module_path` written as `crate::a::b`.
pub(crate) fn display_path(head: &str, path: &[String]) -> String {
    std::iter::once(head)
        .chain(path.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join("::")
}

pub(crate) fn plan(
    model: &RepoModel,
    op: &MoveOp,
    options: &PlanOptions,
) -> Result<Plan, Precondition> {
    let rust = model.rust();
    let from_name = op.from.rsplit('/').next().unwrap_or(&op.from);
    if matches!(from_name, "mod.rs" | "lib.rs" | "main.rs" | "build.rs") {
        return Err(Precondition::UnsupportedModule(format!(
            "`{from_name}` is a crate root, `mod.rs` or build script; it owns a directory"
        )));
    }
    let to_name = op.to.rsplit('/').next().unwrap_or(&op.to);
    if to_name == "mod.rs" {
        return Err(Precondition::DestinationModRs(op.to.clone()));
    }
    let new_name = stem(&op.to);
    if !valid_ident(new_name) {
        return Err(Precondition::BadModuleName(op.to.clone()));
    }
    let file = rust
        .files
        .get(&op.from)
        .ok_or_else(|| Precondition::SourceMissing(op.from.clone()))?;
    let (index, package) = file
        .package
        .map(|i| (i, &rust.packages[i]))
        .ok_or_else(|| Precondition::NoPackage(op.from.clone()))?;
    match rust_owner(&rust.packages, &op.to) {
        Some((i, _)) if i == index => {}
        other => {
            return Err(Precondition::CrossPackage {
                from: package.name.clone(),
                to: other.map_or("(none)".to_string(), |(_, p)| p.name.clone()),
            })
        }
    }
    if file.role != FileRole::Source {
        return Err(Precondition::RoleChange {
            from: file.role,
            why: "only production source files move".to_string(),
        });
    }
    check_dest_role(file.role, &package.root, &op.to)?;
    if !op.to.starts_with(&package.path("src/")) {
        return Err(Precondition::OutsideSourceRoots(op.to.clone()));
    }
    if file.parsed.mod_decls.iter().any(|d| !d.inline) {
        return Err(Precondition::UnsupportedModule(
            "the module declares child modules in files; they would have to move with it"
                .to_string(),
        ));
    }

    // The one target whose module tree reaches the file.
    let trees: Vec<(&(usize, String), &ModuleTree)> = rust
        .crates
        .iter()
        .filter(|((i, _), t)| {
            *i == index && t.modules.iter().any(|m| !m.inline && m.file == op.from)
        })
        .collect();
    let [((_, target_root), tree)] = trees.as_slice() else {
        return Err(Precondition::UnsupportedModule(format!(
            "the file is reached by {} build targets; moving it is ambiguous",
            trees.len()
        )));
    };
    let module = tree
        .modules
        .iter()
        .find(|m| !m.inline && m.file == op.from)
        .expect("the tree was selected for containing this module");
    if module.in_test {
        return Err(Precondition::RoleChange {
            from: FileRole::Test,
            why: "the module is compiled only for tests".to_string(),
        });
    }
    let (decl_file, decl_line) = module
        .decl
        .clone()
        .ok_or_else(|| Precondition::UnsupportedModule("the file is a crate root".to_string()))?;
    let decl = rust
        .files
        .get(&decl_file)
        .and_then(|f| f.parsed.mod_decls.iter().find(|d| d.line == decl_line))
        .ok_or_else(|| {
            Precondition::UnsupportedModule("its declaration is not found".to_string())
        })?;
    if !decl.inline_modules.is_empty() {
        return Err(Precondition::UnsupportedModule(
            "it is declared inside an inline module".to_string(),
        ));
    }
    if decl.path_attr.is_some() {
        return Err(Precondition::UnsupportedModule(
            "it is wired with `#[path]`".to_string(),
        ));
    }
    if is_restricted(decl.visibility) {
        return Err(Precondition::RestrictedVisibility(
            "pub(super)/pub(in …)".to_string(),
        ));
    }

    let dest_dir = parent(&op.to);
    let new_parent = tree
        .modules
        .iter()
        .find(|m| !m.inline && !m.in_test && owned_dir(m) == dest_dir)
        .ok_or_else(|| Precondition::ParentModuleMissing(dest_dir.to_string()))?;
    let mut new_path = new_parent.path.clone();
    new_path.push(new_name.to_string());
    if tree.modules.iter().any(|m| m.path == new_path) {
        return Err(Precondition::DestinationExists(display_path(
            "crate", &new_path,
        )));
    }

    let lib = package.lib();
    let is_lib = lib.is_some_and(|l| &l.root_file == target_root);
    let lib_name = lib.map(|l| l.name.clone());
    let mut warnings = Vec::new();
    if is_lib {
        let public = (1..=module.path.len()).all(|n| {
            tree.modules
                .iter()
                .find(|m| m.path == module.path[..n])
                .is_some_and(|m| m.visibility == Visibility::Public)
        });
        if public {
            let name = lib_name.clone().unwrap_or_default();
            let path = display_path(&name, &module.path);
            if !options.allow_api_change {
                return Err(Precondition::PublicApi(path));
            }
            warnings.push(format!(
                "public API path `{path}` changes to `{}`",
                display_path(&name, &new_path)
            ));
        }
    }
    let old_parent_file = decl_file;
    Ok(Plan {
        op: op.clone(),
        language: Language::Rust,
        package: package.name.clone(),
        package_root: package.root.clone(),
        rust: Some(RustMove {
            package_index: index,
            target_root: target_root.clone(),
            old_path: module.path.clone(),
            new_path,
            old_parent_file,
            new_parent_file: new_parent.file.clone(),
            is_lib,
            lib_name,
        }),
        python: None,
        typescript: None,
        warnings,
    })
}

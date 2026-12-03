//! Bonsai's own edit producer: the rewrite of a move from tree-sitter facts alone.

use super::rust_paths::{self, CrateHead, Rename, Scan};
use super::{python_imports, EditSet, EditSource, TextEdit, WorkspaceEdit};
use crate::error::RefactorError;
use crate::plan::{Language, Plan};
use bonsai_arch_model::RepoModel;
use std::collections::BTreeSet;

/// Every edit that keeps the repository consistent after `plan` moves its file.
pub fn syntax_edits(model: &RepoModel, plan: &Plan) -> Result<WorkspaceEdit, RefactorError> {
    let mut set = EditSet::default();
    match plan.language {
        Language::Rust => rust_edits(model, plan, &mut set)?,
        Language::Python => python_imports::collect(model, plan, &mut set)?,
        Language::TypeScript => {
            let tm = plan
                .typescript
                .as_ref()
                .ok_or_else(|| RefactorError::Edit("not a TypeScript plan".to_string()))?;
            for (file, edits) in &tm.edits {
                for e in edits {
                    set.push(file, e.clone());
                }
            }
        }
    }
    let root = model.root.clone();
    set.finish(EditSource::Syntax, &move |f| {
        std::fs::read_to_string(root.join(f)).ok()
    })
}

fn rust_edits(model: &RepoModel, plan: &Plan, set: &mut EditSet) -> Result<(), RefactorError> {
    let rm = plan
        .rust
        .as_ref()
        .ok_or_else(|| RefactorError::Edit("not a Rust plan".to_string()))?;
    let rust = model.rust();
    let (Some(old_name), Some(new_name)) = (rm.old_path.last(), rm.new_path.last()) else {
        return Err(RefactorError::Edit("empty module path".to_string()));
    };

    // Paths: the module's own crate by `crate::`, the other targets of a library by its name.
    for ((index, root), tree) in &rust.crates {
        if *index != rm.package_index {
            continue;
        }
        let own = *root == rm.target_root;
        if !own && !rm.is_lib {
            continue;
        }
        let head = if own {
            CrateHead::Crate
        } else {
            CrateHead::Named(rm.lib_name.clone().unwrap_or_default())
        };
        let modules: BTreeSet<Vec<String>> = tree.modules.iter().map(|m| m.path.clone()).collect();
        let rename = Rename {
            old: &rm.old_path,
            new: &rm.new_path,
            modules: &modules,
        };
        for m in tree.modules.iter().filter(|m| !m.inline) {
            let Some(file) = rust.files.get(&m.file) else {
                continue;
            };
            let scan = Scan {
                rename: &rename,
                head: &head,
                file_module: &m.path,
                moved: own && m.file == plan.op.from,
            };
            for e in rust_paths::rewrite(&file.text, &scan) {
                set.push(&m.file, e);
            }
        }
    }

    // The declaration: renamed in place, or taken out of the old parent and put in the new.
    let old_text = &rust
        .files
        .get(&rm.old_parent_file)
        .ok_or_else(|| RefactorError::Edit("old parent module not found".to_string()))?
        .text;
    let decl = rust_paths::find_decl(old_text, old_name, new_name).ok_or_else(|| {
        RefactorError::Edit(format!(
            "`mod {old_name};` not found at the top level of `{}`",
            rm.old_parent_file
        ))
    })?;
    if rm.old_parent_file == rm.new_parent_file {
        set.push(
            &rm.old_parent_file,
            TextEdit {
                start: decl.name.start,
                end: decl.name.end,
                new_text: new_name.clone(),
            },
        );
        return Ok(());
    }
    set.push(
        &rm.old_parent_file,
        TextEdit {
            start: decl.lines.start,
            end: decl.lines.end,
            new_text: String::new(),
        },
    );
    let new_text = &rust
        .files
        .get(&rm.new_parent_file)
        .ok_or_else(|| RefactorError::Edit("new parent module not found".to_string()))?
        .text;
    let (at, has_mods) = rust_paths::insertion_point(new_text);
    let mut insert = String::new();
    if at > 0 && !new_text[..at].ends_with('\n') {
        insert.push('\n');
    }
    if !has_mods && at > 0 {
        insert.push('\n');
    }
    insert.push_str(&decl.text);
    insert.push('\n');
    set.push(
        &rm.new_parent_file,
        TextEdit {
            start: at,
            end: at,
            new_text: insert,
        },
    );
    Ok(())
}

//! Blueprints found by convention (`bonsai.blueprint.toml`, `.bonsai/blueprints/*.toml`):
//! each must be valid, a locked one must match its lock, its witnesses must pass, and a
//! superseding one must keep the permanent ports of the shape it replaces.
//!
//! | Problem | Rule |
//! |---|---|
//! | invalid shape, missing or unreadable lock, shape differs from lock | `blueprint-lock` |
//! | a binding points at a missing file, a witness fails | `blueprint-contract` |
//! | duplicate identity, broken supersession | `blueprint-evolution` |

use crate::registry::{BLUEPRINT_CONTRACT, BLUEPRINT_EVOLUTION, BLUEPRINT_LOCK};
use bonsai_arch_config::{Blueprint, BlueprintLock, Lifecycle};
use bonsai_arch_core::{Finding, Location, RuleMeta};
use bonsai_arch_model::RepoModel;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Blueprint files of a repository, sorted.
pub fn discover(root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let at_root = root.join("bonsai.blueprint.toml");
    if at_root.is_file() {
        paths.push(at_root);
    }
    if let Ok(entries) = std::fs::read_dir(root.join(".bonsai/blueprints")) {
        paths.extend(
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("toml")),
        );
    }
    paths.sort();
    paths
}

/// Findings for every discovered blueprint. Runs the witnesses of each locked blueprint
/// whose lock still holds (and only then: a changed witness command never runs).
pub fn evaluate(model: &RepoModel) -> Vec<Finding> {
    let root = &model.root;
    let mut out = Vec::new();
    let mut loaded: BTreeMap<String, (String, Blueprint)> = BTreeMap::new();
    for path in discover(root) {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let push = |out: &mut Vec<Finding>, rule: &'static RuleMeta, message: String| {
            out.push(Finding::new(rule, message, Location::file(rel.clone())));
        };
        let blueprint = match Blueprint::load(&path) {
            Ok(b) => b,
            Err(e) => {
                push(&mut out, &BLUEPRINT_LOCK, e.to_string());
                continue;
            }
        };
        if loaded
            .insert(blueprint.meta.id.clone(), (rel.clone(), blueprint.clone()))
            .is_some()
        {
            push(
                &mut out,
                &BLUEPRINT_EVOLUTION,
                format!("duplicate blueprint identity '{}'", blueprint.meta.id),
            );
        }
        for error in bonsai_arch_blueprint::validate(&blueprint) {
            push(&mut out, &BLUEPRINT_LOCK, error);
        }
        for error in binding_errors(root, &blueprint) {
            push(&mut out, &BLUEPRINT_CONTRACT, error);
        }
        if blueprint.meta.lifecycle != Lifecycle::Locked {
            continue;
        }
        let lock = match BlueprintLock::load(&path.with_extension("lock.json")) {
            Ok(lock) => lock,
            Err(e) => {
                push(&mut out, &BLUEPRINT_LOCK, format!("required lock: {e}"));
                continue;
            }
        };
        let lock_errors = bonsai_arch_blueprint::check_lock(&lock, &blueprint);
        if !lock_errors.is_empty() {
            for error in lock_errors {
                push(&mut out, &BLUEPRINT_LOCK, error);
            }
            continue;
        }
        for result in bonsai_arch_blueprint::run_witnesses_captured(&blueprint, root) {
            if !result.passed {
                push(
                    &mut out,
                    &BLUEPRINT_CONTRACT,
                    format!("witness '{}' failed: {}", result.id, result.detail),
                );
            }
        }
    }
    for (rel, blueprint) in loaded.values() {
        let Some(previous) = blueprint.meta.supersedes.as_deref() else {
            continue;
        };
        let at = || Location::file(rel.clone());
        match loaded.get(previous) {
            Some((_, old)) => out.extend(
                bonsai_arch_blueprint::validate_evolution(old, blueprint)
                    .into_iter()
                    .map(|e| Finding::new(&BLUEPRINT_EVOLUTION, e, at())),
            ),
            None => out.push(Finding::new(
                &BLUEPRINT_EVOLUTION,
                format!(
                    "superseded blueprint '{previous}' is not present; retain historical shapes in .bonsai/blueprints"
                ),
                at(),
            )),
        }
    }
    out
}

/// Bindings are `<repo-path>#<symbol>`; the file must exist.
fn binding_errors(root: &Path, blueprint: &Blueprint) -> Vec<String> {
    let mut errors = Vec::new();
    let mut check = |kind: &str, id: &str, binding: &str| {
        let Some((file, symbol)) = binding.split_once('#') else {
            errors.push(format!(
                "{kind} '{id}': binding '{binding}' must use <repo-path>#<symbol>"
            ));
            return;
        };
        if file.trim().is_empty() || symbol.trim().is_empty() {
            errors.push(format!(
                "{kind} '{id}': binding '{binding}' must name both a file and symbol"
            ));
            return;
        }
        let path = root.join(file);
        if !path.is_file() {
            errors.push(format!(
                "{kind} '{id}': binding file '{}' does not exist",
                path.display()
            ));
        }
    };
    for implementation in &blueprint.implementations {
        for binding in &implementation.bindings {
            check("implementation", &implementation.id, binding);
        }
    }
    for adapter in &blueprint.adapters {
        check("adapter", &adapter.id, &adapter.binding);
    }
    errors.sort();
    errors.dedup();
    errors
}

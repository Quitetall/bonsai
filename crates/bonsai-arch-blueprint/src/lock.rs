//! Creating and checking blueprint locks (schema 2).

use crate::shape::{shape_digest, validate};
use bonsai_arch_config::{
    Blueprint, BlueprintLock, CompatibilityPolicy, Lifecycle, WitnessResult, LOCK_SCHEMA_VERSION,
};
use std::collections::BTreeMap;

/// Freezes a valid, locked-lifecycle blueprint whose every witness passed.
pub fn create_lock(
    blueprint: &Blueprint,
    results: &[WitnessResult],
) -> Result<BlueprintLock, String> {
    let errors = validate(blueprint);
    if !errors.is_empty() {
        return Err(format!("invalid blueprint: {}", errors.join("; ")));
    }
    if blueprint.meta.lifecycle != Lifecycle::Locked {
        return Err("blueprint lifecycle must be locked before creating a lock".into());
    }
    let by_id: BTreeMap<&str, &WitnessResult> =
        results.iter().map(|r| (r.id.as_str(), r)).collect();
    for witness in &blueprint.witnesses {
        let result = by_id
            .get(witness.id.as_str())
            .ok_or_else(|| format!("witness '{}' was not run", witness.id))?;
        if !result.passed {
            return Err(format!(
                "witness '{}' failed: {}",
                witness.id, result.detail
            ));
        }
    }
    let mut witnesses = blueprint.witnesses.clone();
    witnesses.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(BlueprintLock {
        schema_version: LOCK_SCHEMA_VERSION,
        blueprint_id: blueprint.meta.id.clone(),
        shape_digest: shape_digest(blueprint),
        permanent_ports: permanent_ports(blueprint),
        witnesses,
    })
}

/// Every way `blueprint` departs from `lock`, sorted; empty when the lock holds.
pub fn check_lock(lock: &BlueprintLock, blueprint: &Blueprint) -> Vec<String> {
    let mut errors = validate(blueprint);
    if lock.schema_version != LOCK_SCHEMA_VERSION {
        errors.push(format!(
            "unsupported blueprint lock schema {}; recreate the lock with this Bonsai version",
            lock.schema_version
        ));
    }
    if lock.blueprint_id != blueprint.meta.id {
        errors.push(format!(
            "lock belongs to '{}' not '{}'",
            lock.blueprint_id, blueprint.meta.id
        ));
    }
    let current = shape_digest(blueprint);
    if lock.shape_digest != current {
        errors.push(format!(
            "locked shape changed: {} -> {}; create a new blueprint identity",
            lock.shape_digest, current
        ));
    }
    if permanent_ports(blueprint) != lock.permanent_ports {
        errors.push("permanent port set changed".into());
    }
    let mut witnesses = blueprint.witnesses.clone();
    witnesses.sort_by(|a, b| a.id.cmp(&b.id));
    if witnesses != lock.witnesses {
        errors.push("witness contract changed".into());
    }
    errors.sort();
    errors.dedup();
    errors
}

fn permanent_ports(blueprint: &Blueprint) -> Vec<String> {
    let mut ports: Vec<String> = blueprint
        .ports
        .iter()
        .filter(|p| p.compatibility == CompatibilityPolicy::Permanent)
        .map(|p| p.id.clone())
        .collect();
    ports.sort();
    ports
}

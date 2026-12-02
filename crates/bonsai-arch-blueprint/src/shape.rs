//! Blueprint shape: validation, evolution between identities, and the shape digest that
//! identifies a logical shape across implementation changes.

use bonsai_arch_config::{Blueprint, CompatibilityPolicy, Direction, Port, WitnessKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Validate authored shape without reading source or running witnesses.
pub fn validate(bp: &Blueprint) -> Vec<String> {
    let mut errors = Vec::new();
    if bp.meta.id.trim().is_empty() {
        errors.push("blueprint id must not be empty".into());
    }
    unique(
        "slot",
        bp.slots.iter().map(|slot| slot.id.as_str()),
        &mut errors,
    );
    unique(
        "port",
        bp.ports.iter().map(|port| port.id.as_str()),
        &mut errors,
    );
    unique(
        "implementation",
        bp.implementations.iter().map(|item| item.id.as_str()),
        &mut errors,
    );
    unique(
        "adapter",
        bp.adapters.iter().map(|item| item.id.as_str()),
        &mut errors,
    );
    unique(
        "witness",
        bp.witnesses.iter().map(|item| item.id.as_str()),
        &mut errors,
    );
    for (kind, id) in bp
        .slots
        .iter()
        .map(|item| ("slot", item.id.as_str()))
        .chain(bp.ports.iter().map(|item| ("port", item.id.as_str())))
    {
        if !safe_id(id) {
            errors.push(format!(
                "{kind} id '{id}' must use only letters, digits, '.', '-', or '_'"
            ));
        }
    }

    let slots: BTreeSet<&str> = bp.slots.iter().map(|slot| slot.id.as_str()).collect();
    let ports: BTreeMap<&str, &Port> = bp
        .ports
        .iter()
        .map(|port| (port.id.as_str(), port))
        .collect();
    let witnesses: BTreeSet<&str> = bp.witnesses.iter().map(|w| w.id.as_str()).collect();

    for port in &bp.ports {
        if !slots.contains(port.slot.as_str()) {
            errors.push(format!(
                "port '{}': slot '{}' does not exist",
                port.id, port.slot
            ));
        }
        if port.schema.trim().is_empty() {
            errors.push(format!("port '{}': schema must not be empty", port.id));
        }
    }
    for flow in &bp.flows {
        match ports.get(flow.from.as_str()) {
            None => errors.push(format!("flow: source port '{}' does not exist", flow.from)),
            Some(port) if port.direction != Direction::Output => errors.push(format!(
                "flow: source port '{}' is not an output",
                flow.from
            )),
            _ => {}
        }
        match ports.get(flow.to.as_str()) {
            None => errors.push(format!("flow: target port '{}' does not exist", flow.to)),
            Some(port) if port.direction != Direction::Input => {
                errors.push(format!("flow: target port '{}' is not an input", flow.to))
            }
            _ => {}
        }
    }
    for implementation in &bp.implementations {
        if implementation.slots.is_empty() {
            errors.push(format!("implementation '{}': no slots", implementation.id));
        }
        if implementation.bindings.is_empty()
            || implementation
                .bindings
                .iter()
                .any(|binding| binding.trim().is_empty())
        {
            errors.push(format!(
                "implementation '{}': no concrete bindings",
                implementation.id
            ));
        }
        for slot in &implementation.slots {
            if !slots.contains(slot.as_str()) {
                errors.push(format!(
                    "implementation '{}': slot '{}' does not exist",
                    implementation.id, slot
                ));
            }
        }
        if implementation.slots.len() > 1 {
            for slot in &implementation.slots {
                if bp
                    .slots
                    .iter()
                    .find(|candidate| candidate.id == *slot)
                    .is_some_and(|candidate| !candidate.allow_fusion)
                {
                    errors.push(format!(
                        "implementation '{}': fused slot '{}' does not allow fusion",
                        implementation.id, slot
                    ));
                }
            }
            let fused: BTreeSet<&str> = implementation.slots.iter().map(String::as_str).collect();
            let has_differential_witness = bp.witnesses.iter().any(|witness| {
                witness.kind == WitnessKind::Differential
                    && fused
                        .iter()
                        .all(|slot| witness.covers.iter().any(|covered| covered == slot))
            });
            if !has_differential_witness {
                errors.push(format!(
                    "implementation '{}': fused slots require a differential witness covering every slot",
                    implementation.id
                ));
            }
        }
    }
    let adapter_sources: BTreeSet<&str> = bp
        .adapters
        .iter()
        .map(|adapter| adapter.from.as_str())
        .collect();
    for adapter in &bp.adapters {
        if adapter.binding.trim().is_empty() {
            errors.push(format!(
                "adapter '{}': implementation binding is empty",
                adapter.id
            ));
        }
        if !ports.contains_key(adapter.from.as_str()) {
            errors.push(format!(
                "adapter '{}': from port '{}' does not exist",
                adapter.id, adapter.from
            ));
        }
        if !ports.contains_key(adapter.to.as_str()) {
            errors.push(format!(
                "adapter '{}': to port '{}' does not exist",
                adapter.id, adapter.to
            ));
        }
        if adapter_sources.contains(adapter.to.as_str()) {
            errors.push(format!(
                "adapter '{}': adapter chain through '{}' is forbidden; adapt directly to the current port",
                adapter.id, adapter.to
            ));
        }
        if adapter.witnesses.is_empty() {
            errors.push(format!(
                "adapter '{}': no compatibility witnesses",
                adapter.id
            ));
        }
        for witness in &adapter.witnesses {
            if !witnesses.contains(witness.as_str()) {
                errors.push(format!(
                    "adapter '{}': witness '{}' does not exist",
                    adapter.id, witness
                ));
            }
        }
    }
    let coverable: BTreeSet<&str> = slots.iter().copied().chain(ports.keys().copied()).collect();
    for witness in &bp.witnesses {
        for covered in &witness.covers {
            if !coverable.contains(covered.as_str()) {
                errors.push(format!(
                    "witness '{}': target '{}' does not exist",
                    witness.id, covered
                ));
            }
        }
    }

    if has_unmarked_cycle(bp, &ports) {
        errors.push("flow cycle must include an explicitly stateful flow".into());
    }
    errors.sort();
    errors.dedup();
    errors
}

/// Validate a new blueprint identity against the complete compatibility surface of the
/// shape it supersedes. Because every generation carries all historical permanent ports,
/// applying this rule at each transition preserves compatibility transitively.
pub fn validate_evolution(old: &Blueprint, new: &Blueprint) -> Vec<String> {
    let mut errors = validate(new);
    if old.meta.id == new.meta.id {
        errors.push("an evolved shape must use a new blueprint identity".into());
    }
    if new.meta.supersedes.as_deref() != Some(old.meta.id.as_str()) {
        errors.push(format!(
            "blueprint '{}' must supersede '{}'",
            new.meta.id, old.meta.id
        ));
    }
    let current_ports: BTreeMap<&str, &Port> = new
        .ports
        .iter()
        .map(|port| (port.id.as_str(), port))
        .collect();
    for historical in old
        .ports
        .iter()
        .filter(|port| port.compatibility == CompatibilityPolicy::Permanent)
    {
        match current_ports.get(historical.id.as_str()) {
            Some(current) if *current == historical => {}
            Some(_) => errors.push(format!(
                "historical permanent port '{}' changed; retain its complete contract and adapt directly below it",
                historical.id
            )),
            None => errors.push(format!(
                "historical permanent port '{}' is missing; retain it so old callers remain supported",
                historical.id
            )),
        }
        let slot_is_executable = |slot: &str| {
            new.implementations.iter().any(|implementation| {
                implementation.slots.iter().any(|item| item == slot)
                    && !implementation.bindings.is_empty()
                    && implementation
                        .bindings
                        .iter()
                        .all(|binding| !binding.trim().is_empty())
            })
        };
        let compatibility_witness = new
            .witnesses
            .iter()
            .any(|witness| witness.covers.iter().any(|item| item == &historical.id));
        if !compatibility_witness {
            errors.push(format!(
                "historical permanent port '{}' has no compatibility witness covering it",
                historical.id
            ));
        }
        let native = current_ports
            .get(historical.id.as_str())
            .is_some_and(|port| slot_is_executable(&port.slot))
            && compatibility_witness;
        let direct_adapter = new.adapters.iter().any(|adapter| {
            adapter.from == historical.id
                && !adapter.binding.trim().is_empty()
                && adapter.witnesses.iter().any(|id| {
                    new.witnesses.iter().any(|witness| {
                        witness.id == *id
                            && witness
                                .covers
                                .iter()
                                .any(|covered| covered == &historical.id)
                    })
                })
                && current_ports
                    .get(adapter.to.as_str())
                    .is_some_and(|port| slot_is_executable(&port.slot))
        });
        if !native && !direct_adapter {
            errors.push(format!(
                "historical permanent port '{}' has no executable native or direct-adapter path into the new shape",
                historical.id
            ));
        }
    }
    errors.sort();
    errors.dedup();
    errors
}

/// Digest only logical shape. Implementations, witnesses, description, and lifecycle are
/// deliberately excluded so compatible implementation evolution keeps one shape identity.
pub fn shape_digest(bp: &Blueprint) -> String {
    let mut slots: Vec<_> = bp
        .slots
        .iter()
        .map(|slot| {
            let mut invariants = slot.invariants.clone();
            invariants.sort();
            (slot.id.as_str(), invariants, slot.allow_fusion)
        })
        .collect();
    let mut ports = bp.ports.clone();
    let mut flows = bp.flows.clone();
    slots.sort_by(|a, b| a.0.cmp(b.0));
    ports.sort_by(|a, b| a.id.cmp(&b.id));
    flows.sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));
    let bytes = serde_json::to_vec(&(slots, ports, flows)).expect("shape is serializable");
    format!("b3:{}", blake3::hash(&bytes).to_hex())
}

/// How a new version of a blueprint relates to the old one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeClass {
    NoChange,
    ImplementationOnly,
    NewShapeRequired,
}

/// The change class between two blueprints and both shape digests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShapeDiff {
    pub class: ChangeClass,
    pub old_digest: String,
    pub new_digest: String,
}

impl ShapeDiff {
    /// Classifies the change from `old` to `new`.
    pub fn between(old: &Blueprint, new: &Blueprint) -> Self {
        let old_digest = shape_digest(old);
        let new_digest = shape_digest(new);
        let class = if old_digest != new_digest {
            ChangeClass::NewShapeRequired
        } else if old.implementations != new.implementations || old.adapters != new.adapters {
            ChangeClass::ImplementationOnly
        } else {
            ChangeClass::NoChange
        };
        Self {
            class,
            old_digest,
            new_digest,
        }
    }
}

fn unique<'a>(kind: &str, ids: impl Iterator<Item = &'a str>, errors: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    for id in ids {
        if id.trim().is_empty() {
            errors.push(format!("{kind} id must not be empty"));
        } else if !seen.insert(id) {
            errors.push(format!("duplicate {kind} id '{id}'"));
        }
    }
}

/// A cycle remaining after stateful edges are removed is undeclared combinational recursion.
fn has_unmarked_cycle(blueprint: &Blueprint, ports: &BTreeMap<&str, &Port>) -> bool {
    let mut edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for flow in blueprint.flows.iter().filter(|flow| !flow.stateful) {
        if let (Some(from), Some(to)) = (ports.get(flow.from.as_str()), ports.get(flow.to.as_str()))
        {
            edges
                .entry(from.slot.as_str())
                .or_default()
                .push(to.slot.as_str());
        }
    }
    fn visit<'a>(
        node: &'a str,
        edges: &BTreeMap<&'a str, Vec<&'a str>>,
        active: &mut BTreeSet<&'a str>,
        done: &mut BTreeSet<&'a str>,
    ) -> bool {
        if active.contains(node) {
            return true;
        }
        if done.contains(node) {
            return false;
        }
        active.insert(node);
        if edges
            .get(node)
            .is_some_and(|next| next.iter().any(|child| visit(child, edges, active, done)))
        {
            return true;
        }
        active.remove(node);
        done.insert(node);
        false
    }
    let mut active = BTreeSet::new();
    let mut done = BTreeSet::new();
    edges
        .keys()
        .any(|node| visit(node, &edges, &mut active, &mut done))
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

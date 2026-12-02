//! Facts derived from blueprints and SCIP indexes.

use crate::{Fact, FactObject, SourceRef};
use bonsai_arch_config::Blueprint;
use bonsai_arch_scip::SemanticIndex;
use std::collections::BTreeMap;

/// The facts a blueprint states: slot and port membership, slot dependencies implied by flows,
/// and which implementation realizes which slot. `locator` names the blueprint file.
pub fn facts_from_blueprint(blueprint: &Blueprint, locator: &str) -> Vec<Fact> {
    let source_bytes =
        serde_json::to_vec(blueprint).expect("Blueprint contains only serializable values");
    let source = SourceRef {
        adapter: "bonsai-blueprint".into(),
        locator: locator.into(),
        digest: format!("b3:{}", blake3::hash(&source_bytes).to_hex()),
    };
    let entity = |kind: &str, id: &str| format!("{}#{kind}/{id}", blueprint.meta.id);
    let mut facts = Vec::new();
    let mut add_entity = |subject: String, predicate: &str, object: String| {
        facts.push(Fact {
            subject,
            predicate: predicate.into(),
            object: FactObject::Entity(object),
            attributes: BTreeMap::new(),
            source: source.clone(),
        });
    };
    for slot in &blueprint.slots {
        add_entity(
            entity("slot", &slot.id),
            "member-of",
            blueprint.meta.id.clone(),
        );
    }
    for port in &blueprint.ports {
        add_entity(
            entity("port", &port.id),
            "member-of",
            entity("slot", &port.slot),
        );
    }
    let ports: BTreeMap<&str, &str> = blueprint
        .ports
        .iter()
        .map(|port| (port.id.as_str(), port.slot.as_str()))
        .collect();
    for flow in &blueprint.flows {
        if let (Some(from), Some(to)) = (ports.get(flow.from.as_str()), ports.get(flow.to.as_str()))
        {
            add_entity(entity("slot", to), "depends-on", entity("slot", from));
        }
    }
    for implementation in &blueprint.implementations {
        for slot in &implementation.slots {
            add_entity(
                entity("implementation", &implementation.id),
                "realizes",
                entity("slot", slot),
            );
        }
    }
    facts.sort();
    facts.dedup();
    facts
}

/// The facts of a SCIP index: where each symbol is defined, which symbols reference which, and
/// which files depend on which. `locator` names the index file and `digest` is the `b3:` hash
/// of its bytes.
pub fn facts_from_scip(index: &SemanticIndex, locator: &str, digest: &str) -> Vec<Fact> {
    let source = SourceRef {
        adapter: "scip".into(),
        locator: locator.into(),
        digest: digest.into(),
    };
    let symbol_id = |id: &str| format!("scip:symbol/{id}");
    let file_id = |id: &str| format!("scip:file/{id}");
    let mut facts = Vec::new();
    for (id, symbol) in &index.symbols {
        let mut attributes = BTreeMap::new();
        attributes.insert("display".into(), symbol.display_name.clone());
        attributes.insert("kind".into(), symbol.kind.to_string());
        attributes.insert("line".into(), symbol.line.to_string());
        attributes.insert(
            "implementation".into(),
            symbol.is_implementation.to_string(),
        );
        facts.push(Fact {
            subject: symbol_id(id),
            predicate: "defined-in".into(),
            object: FactObject::Entity(file_id(&symbol.file)),
            attributes,
            source: source.clone(),
        });
    }
    let mut depends = |from: String, to: String| {
        facts.push(Fact {
            subject: from,
            predicate: "depends-on".into(),
            object: FactObject::Entity(to),
            attributes: BTreeMap::new(),
            source: source.clone(),
        });
    };
    for (from, targets) in &index.refs {
        for target in targets {
            depends(symbol_id(from), symbol_id(target));
        }
    }
    for (from, targets) in &index.file_deps {
        for target in targets {
            depends(file_id(from), file_id(target));
        }
    }
    facts.sort();
    facts.dedup();
    facts
}

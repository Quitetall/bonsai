//! The loaders read every file kind and write it back byte for byte.
//!
//! Set `BONSAI_COMPAT_LAMQUANT=<LamQuant checkout>` to also check LamQuant's real files.

use bonsai_arch_config::{BaselineFile, Blueprint, BlueprintLock, ConfigFile, WitnessResult};
use serde_json::Value;
use std::path::{Path, PathBuf};

const OWN_CONFIG: &str = include_str!("../../../bonsai.toml");

const FULL_CONFIG: &str = r#"[bonsai]
root = "."
version = 1
skip = ["target", ".git"]
max_init_depth = 4

[docs]
compose = "make docs"

[rules]
layers = ["core", "app"]
max_files_per_dir = 40
enforce_placement = true
forbid_cycles = true
max_depth = 6
max_layers = 4
allow = ["conformance-layering:legacy/**", "contract-seal"]

[[contract]]
path = "src/core"
level = "core"
when_defines = "MAGIC"
must_impl = "Codec"
forbid = ["unsafe ", "std::process"]
sealed = "Codec"

[[node]]
id = "src/core"
kind = "composite"
plane = "code"
parent = "."
anchors = ["src/core"]
depends_on = ["src/app"]

[node.facets]
layer = "core"
language = "rust"
"#;

const DEFAULT_ONLY: &str = "";

fn our_value(text: &str) -> Value {
    let file = ConfigFile::parse_at(Path::new("bonsai.toml"), text).expect("we parse");
    assert_eq!(
        file.to_text(),
        text,
        "document must round-trip byte for byte"
    );
    let mut value = serde_json::to_value(&file.config).unwrap();
    value.as_object_mut().unwrap().remove("github");
    value
}

#[test]
fn own_config_loads() {
    let value = our_value(OWN_CONFIG);
    assert_eq!(value["bonsai"]["root"], ".");
}

#[test]
fn every_key_loads() {
    let value = our_value(FULL_CONFIG);
    assert_eq!(value["bonsai"]["root"], ".");
    assert_eq!(value["bonsai"]["version"], 1);
    assert_eq!(
        value["bonsai"]["skip"],
        serde_json::json!(["target", ".git"])
    );
    assert_eq!(value["bonsai"]["max_init_depth"], 4);
    assert_eq!(value["rules"]["max_files_per_dir"], 40);
    assert_eq!(value["rules"]["max_depth"], 6);
    assert_eq!(value["rules"]["max_layers"], 4);
    assert_eq!(value["rules"]["layers"], serde_json::json!(["core", "app"]));
    assert_eq!(value["docs"]["compose"], "make docs");
}

#[test]
fn defaults_load() {
    let value = our_value(DEFAULT_ONLY);
    assert_eq!(value["bonsai"]["root"], ".");
    let skip: Vec<&str> = value["bonsai"]["skip"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(skip, bonsai_arch_config::DEFAULT_SKIP);
    assert!(!skip.contains(&"graphify-out"));
}

#[test]
fn github_profile_is_kept_as_raw_toml() {
    let text = "[github]\nprofile = \"public\"\nrepository = \"o/r\"\nfuture_key = 3\n";
    let file = ConfigFile::parse_at(Path::new("bonsai.toml"), text).unwrap();
    let github = file.config.github.expect("github table");
    assert_eq!(github["repository"].as_str(), Some("o/r"));
    assert_eq!(github["future_key"].as_integer(), Some(3));
}

const BLUEPRINT: &str = r#"[blueprint]
id = "demo.v1"
lifecycle = "locked"
description = "d"

[[slot]]
id = "a"
responsibility = "r"
invariants = ["i"]
allow_fusion = true

[[slot]]
id = "b"

[[port]]
id = "out"
slot = "a"
direction = "output"
schema = "S/v1"
version = "1"
compatibility = "permanent"

[[port]]
id = "in"
slot = "b"
direction = "input"
schema = "S/v1"

[[flow]]
from = "out"
to = "in"
stateful = true

[[implementation]]
id = "impl"
slots = ["a", "b"]
bindings = ["src/a.rs"]

[[adapter]]
id = "ad"
from = "out"
to = "in"
witnesses = ["w"]

[[witness]]
id = "w"
kind = "differential"
command = "true"
covers = ["out"]
"#;

#[test]
fn blueprint_loads_every_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.toml");
    std::fs::write(&path, BLUEPRINT).unwrap();
    let bp = Blueprint::load(&path).unwrap();
    assert_eq!(bp.meta.id, "demo.v1");
    assert_eq!(bp.meta.description, "d");
    assert_eq!(bp.slots.len(), 2);
    assert_eq!(bp.ports.len(), 2);
    assert_eq!(bp.flows.len(), 1);
    assert_eq!(bp.witnesses.len(), 1);
}

#[test]
fn lock_and_results_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let lock_text = "{\n  \"schema_version\": 2,\n  \"blueprint_id\": \"demo.v1\",\n  \"shape_digest\": \"abc\",\n  \"permanent_ports\": [\n    \"out\"\n  ],\n  \"witnesses\": [\n    {\n      \"id\": \"w\",\n      \"kind\": \"differential\",\n      \"command\": \"true\",\n      \"covers\": [\n        \"out\"\n      ]\n    }\n  ]\n}\n";
    let results = vec![WitnessResult {
        id: "w".into(),
        passed: true,
        detail: String::new(),
    }];
    let results_text = serde_json::to_string_pretty(&results).unwrap() + "\n";
    std::fs::write(dir.join("lock.json"), lock_text).unwrap();
    std::fs::write(dir.join("results.json"), &results_text).unwrap();
    let ours = BlueprintLock::load(&dir.join("lock.json")).unwrap();
    assert_eq!(ours.schema_version, bonsai_arch_config::LOCK_SCHEMA_VERSION);
    assert_eq!(ours.blueprint_id, "demo.v1");
    assert_eq!(ours.to_text(), lock_text);
    let ours = WitnessResult::load_all(&dir.join("results.json")).unwrap();
    assert_eq!(ours, results);
    assert_eq!(WitnessResult::to_text(&ours), results_text);
}

#[test]
fn baseline_round_trips_and_keeps_notes() {
    let text = "{\n  \"min_score\": 0.5,\n  \"max_dup_files\": 3,\n  \"_note\": \"n\",\n  \"max_empty_dirs\": 1,\n  \"max_dead\": 7\n}\n";
    let ours = BaselineFile::parse_at(Path::new("b"), text).unwrap();
    let value = serde_json::to_value(&ours.baseline).unwrap();
    assert_eq!(value["max_dup_files"], 3);
    assert_eq!(value["max_dead"], 7);
    assert_eq!(ours.notes().count(), 1);
    assert_eq!(ours.to_text(), text);
}

/// LamQuant's real files, when a checkout is available.
#[test]
fn lamquant_files_load_and_round_trip() {
    let Some(root) = std::env::var_os("BONSAI_COMPAT_LAMQUANT").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_LAMQUANT unset: skipping LamQuant's real files");
        return;
    };
    let text = std::fs::read_to_string(root.join("bonsai.toml")).unwrap();
    our_value(&text);

    let text = std::fs::read_to_string(root.join("bonsai.lean.json")).unwrap();
    let file = BaselineFile::parse_at(Path::new("bonsai.lean.json"), &text).unwrap();
    assert!(
        file.notes().count() > 0,
        "LamQuant keeps notes in its baseline"
    );
    assert_eq!(file.to_text(), text, "bonsai.lean.json must round-trip");

    let dir = root.join(".bonsai/blueprints");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        let text = std::fs::read_to_string(&path).unwrap();
        if name.ends_with(".lock.json") {
            assert_eq!(
                BlueprintLock::load(&path).unwrap().to_text(),
                text,
                "{name}"
            );
        } else if name.ends_with(".witnesses.json") {
            let results = WitnessResult::load_all(&path).unwrap();
            assert_eq!(WitnessResult::to_text(&results), text, "{name}");
        } else if name.ends_with(".toml") {
            Blueprint::load(&path).unwrap();
        } else {
            continue;
        }
        seen += 1;
    }
    assert!(
        seen >= 3,
        "expected a blueprint, its lock and its results in {dir:?}"
    );
}

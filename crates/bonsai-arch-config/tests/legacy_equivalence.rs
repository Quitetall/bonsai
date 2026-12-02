//! The loaders must read every file exactly as Bonsai 0.1 did.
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

fn legacy_value(text: &str) -> Value {
    let config = bonsai::Config::from_toml(text).expect("legacy parses");
    let mut value = serde_json::to_value(config).unwrap();
    // The GitHub profile moves to bonsai-github; this crate keeps it as raw TOML.
    value.as_object_mut().unwrap().remove("github");
    value
}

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

fn assert_same_config(text: &str) {
    let mut theirs = legacy_value(text);
    let ours = our_value(text);
    // One deliberate change: `graphify-out` (a LamQuant directory) left the default skip
    // list. A repository that wants it lists it in `[bonsai].skip`.
    if !text.contains("skip") {
        let skip = theirs["bonsai"]["skip"].as_array_mut().unwrap();
        let before = skip.len();
        skip.retain(|v| v != "graphify-out");
        assert_eq!(skip.len(), before - 1, "legacy default skip changed");
    }
    assert_eq!(ours, theirs);
}

#[test]
fn own_config_matches() {
    assert_same_config(OWN_CONFIG);
}

#[test]
fn every_key_matches() {
    assert_same_config(FULL_CONFIG);
}

#[test]
fn defaults_match() {
    assert_same_config(DEFAULT_ONLY);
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
fn blueprint_matches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.toml");
    std::fs::write(&path, BLUEPRINT).unwrap();
    let ours = serde_json::to_value(Blueprint::load(&path).unwrap()).unwrap();
    let theirs =
        serde_json::to_value(bonsai::blueprint::Blueprint::from_toml(BLUEPRINT).unwrap()).unwrap();
    assert_eq!(ours, theirs);
}

#[test]
fn lock_and_results_match_and_round_trip() {
    // A lockable shape: BLUEPRINT minus its implementation and adapter, which exist to
    // exercise every key and do not validate.
    let start = BLUEPRINT.find("[[implementation]]").unwrap();
    let end = BLUEPRINT.find("[[witness]]").unwrap();
    let lockable = format!("{}{}", &BLUEPRINT[..start], &BLUEPRINT[end..]);
    let legacy_bp = bonsai::blueprint::Blueprint::from_toml(&lockable).unwrap();
    let results = vec![bonsai::blueprint::WitnessResult::passed("w")];
    let lock = bonsai::blueprint::BlueprintLock::create(&legacy_bp, &results).unwrap();
    let lock_text = lock.to_json().unwrap();
    let results_text = serde_json::to_string_pretty(&results).unwrap() + "\n";

    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    std::fs::write(dir.join("lock.json"), &lock_text).unwrap();
    std::fs::write(dir.join("results.json"), &results_text).unwrap();
    let ours = BlueprintLock::load(&dir.join("lock.json")).unwrap();
    assert_eq!(ours.schema_version, bonsai_arch_config::LOCK_SCHEMA_VERSION);
    assert_eq!(ours.to_text(), lock_text);
    let ours = WitnessResult::load_all(&dir.join("results.json")).unwrap();
    assert_eq!(WitnessResult::to_text(&ours), results_text);
}

#[test]
fn baseline_reads_what_legacy_reads() {
    let text = "{\n  \"min_score\": 0.5,\n  \"max_dup_files\": 3,\n  \"_note\": \"n\",\n  \"max_empty_dirs\": 1,\n  \"max_dead\": 7\n}\n";
    let theirs: bonsai::LeanBaseline = serde_json::from_str(text).unwrap();
    let ours = BaselineFile::parse_at(Path::new("b"), text).unwrap();
    assert_eq!(
        serde_json::to_value(&ours.baseline).unwrap(),
        serde_json::to_value(&theirs).unwrap()
    );
    assert_eq!(ours.to_text(), text);
}

/// LamQuant's real files, when a checkout is available.
#[test]
fn lamquant_files_match_and_round_trip() {
    let Some(root) = std::env::var_os("BONSAI_COMPAT_LAMQUANT").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_LAMQUANT unset: skipping LamQuant's real files");
        return;
    };
    let text = std::fs::read_to_string(root.join("bonsai.toml")).unwrap();
    assert_same_config(&text);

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
            let ours = serde_json::to_value(Blueprint::load(&path).unwrap()).unwrap();
            let theirs =
                serde_json::to_value(bonsai::blueprint::Blueprint::from_toml(&text).unwrap())
                    .unwrap();
            assert_eq!(ours, theirs, "{name}");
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

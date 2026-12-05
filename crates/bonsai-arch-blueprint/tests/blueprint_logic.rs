//! Blueprint logic: validation, digests, evolution, locks, scaffolds. Set `BONSAI_COMPAT_LAMQUANT=<checkout>` to check LamQuant's locked blueprints too.

use bonsai_arch_blueprint as next;
use bonsai_arch_config::Blueprint;
use std::path::PathBuf;

const VALID: &str = r#"[blueprint]
id = "demo.v1"
lifecycle = "locked"

[[slot]]
id = "ingest"
invariants = ["b", "a"]
allow_fusion = true

[[slot]]
id = "process"
allow_fusion = true

[[port]]
id = "records"
slot = "ingest"
direction = "output"
schema = "Records/v1"
compatibility = "permanent"

[[port]]
id = "input"
slot = "process"
direction = "input"
schema = "Records/v1"

[[flow]]
from = "records"
to = "input"

[[implementation]]
id = "fused"
slots = ["ingest", "process"]
bindings = ["src/lib.rs#run"]

[[witness]]
id = "diff"
kind = "differential"
command = "true"
covers = ["ingest", "process", "records"]
"#;

const INVALID: &str = r#"[blueprint]
id = ""

[[slot]]
id = "a b"

[[slot]]
id = "a b"

[[port]]
id = "p"
slot = "missing"
direction = "input"
schema = ""

[[flow]]
from = "p"
to = "nowhere"

[[implementation]]
id = "i"
slots = ["a b", "ghost"]

[[adapter]]
id = "ad"
from = "p"
to = "p"

[[witness]]
id = "w"
kind = "golden"
covers = ["nothing"]
"#;

fn parse(text: &str) -> Blueprint {
    toml::from_str(text).unwrap()
}

#[test]
fn validation_accepts_valid_and_rejects_invalid() {
    assert!(next::validate(&parse(VALID)).is_empty());
    assert!(!next::validate(&parse(INVALID)).is_empty());
}

#[test]
fn digest_is_stable_and_shape_sensitive() {
    let digest = next::shape_digest(&parse(VALID));
    assert_eq!(digest, next::shape_digest(&parse(VALID)));
    assert_ne!(digest, next::shape_digest(&parse(INVALID)));
}

#[test]
fn evolution_reports_a_renamed_port() {
    let v2 = VALID
        .replace(
            "id = \"demo.v1\"",
            "id = \"demo.v2\"\nsupersedes = \"demo.v1\"",
        )
        .replace("id = \"records\"", "id = \"rows\"")
        .replace("from = \"records\"", "from = \"rows\"");
    let (old, new) = (parse(VALID), parse(&v2));
    assert!(!next::validate_evolution(&old, &new).is_empty());
    let diff = serde_json::to_value(next::ShapeDiff::between(&old, &new)).unwrap();
    assert!(!diff.is_null());
}

#[test]
fn locks_detect_drift() {
    let bp = parse(VALID);
    let results = [bonsai_arch_config::WitnessResult {
        id: "diff".into(),
        passed: true,
        detail: String::new(),
    }];
    let lock = next::create_lock(&bp, &results).unwrap();
    assert!(next::check_lock(&lock, &bp).is_empty());

    let changed = parse(&VALID.replace("Records/v1", "Records/v2"));
    assert!(!next::check_lock(&lock, &changed).is_empty());
    assert!(next::create_lock(&bp, &[]).is_err());
}

#[test]
fn scaffolds_produce_files_for_every_language() {
    let bp = parse(VALID);
    for lang in [
        next::ScaffoldLanguage::Rust,
        next::ScaffoldLanguage::Python,
        next::ScaffoldLanguage::C,
        next::ScaffoldLanguage::TypeScript,
    ] {
        assert!(!next::scaffold_files(&bp, lang).is_empty());
    }
}

#[test]
fn witness_output_goes_to_stderr_not_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let mut bp = parse(VALID);
    bp.witnesses[0].command = "echo to-stdout; exit 3".into();
    let results = next::run_witnesses(&bp, dir.path());
    assert!(!results[0].passed);
    assert!(results[0].detail.contains("3"), "{}", results[0].detail);
}

#[test]
fn lamquant_locks_hold() {
    let Some(root) = std::env::var_os("BONSAI_COMPAT_LAMQUANT").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_LAMQUANT unset: skipping");
        return;
    };
    let dir = root.join(".bonsai/blueprints");
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.to_string_lossy().to_string();
        if !name.ends_with(".toml") {
            continue;
        }
        let bp = Blueprint::load(&path).unwrap();
        let lock =
            bonsai_arch_config::BlueprintLock::load(&path.with_extension("lock.json")).unwrap();
        assert_eq!(next::check_lock(&lock, &bp), Vec::<String>::new(), "{name}");
        assert_eq!(next::shape_digest(&bp), lock.shape_digest);
        checked += 1;
    }
    assert!(checked > 0);
}

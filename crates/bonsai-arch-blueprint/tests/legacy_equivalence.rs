//! Blueprint logic must agree with Bonsai 0.x byte for byte: digests are committed in lock
//! files. Set `BONSAI_COMPAT_LAMQUANT=<checkout>` to check LamQuant's locked blueprints too.

use bonsai::blueprint as legacy;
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

fn both(text: &str) -> (Blueprint, legacy::Blueprint) {
    (
        toml::from_str(text).unwrap(),
        legacy::Blueprint::from_toml(text).unwrap(),
    )
}

#[test]
fn digests_match() {
    for text in [VALID, INVALID] {
        let (ours, theirs) = both(text);
        assert_eq!(next::shape_digest(&ours), theirs.shape_digest());
    }
}

#[test]
fn validation_messages_match() {
    for text in [VALID, INVALID] {
        let (ours, theirs) = both(text);
        assert_eq!(next::validate(&ours), theirs.validate());
    }
    assert!(next::validate(&both(VALID).0).is_empty());
}

#[test]
fn evolution_matches() {
    let v2 = VALID
        .replace(
            "id = \"demo.v1\"",
            "id = \"demo.v2\"\nsupersedes = \"demo.v1\"",
        )
        .replace("id = \"records\"", "id = \"rows\"")
        .replace("from = \"records\"", "from = \"rows\"");
    let (old_ours, old_theirs) = both(VALID);
    let (new_ours, new_theirs) = both(&v2);
    let ours = next::validate_evolution(&old_ours, &new_ours);
    assert!(!ours.is_empty());
    assert_eq!(
        ours,
        legacy::Blueprint::validate_evolution(&old_theirs, &new_theirs)
    );
    let ours = next::ShapeDiff::between(&old_ours, &new_ours);
    let theirs = legacy::ShapeDiff::between(&old_theirs, &new_theirs);
    assert_eq!(
        serde_json::to_value(ours).unwrap(),
        serde_json::to_value(theirs).unwrap()
    );
}

#[test]
fn locks_match() {
    let (ours, theirs) = both(VALID);
    let results = [bonsai_arch_config::WitnessResult {
        id: "diff".into(),
        passed: true,
        detail: String::new(),
    }];
    let our_lock = next::create_lock(&ours, &results).unwrap();
    let their_lock =
        legacy::BlueprintLock::create(&theirs, &[legacy::WitnessResult::passed("diff")]).unwrap();
    assert_eq!(our_lock.to_text(), their_lock.to_json().unwrap());
    assert!(next::check_lock(&our_lock, &ours).is_empty());

    let changed = VALID.replace("Records/v1", "Records/v2");
    let (ours2, theirs2) = both(&changed);
    assert_eq!(
        next::check_lock(&our_lock, &ours2),
        their_lock.check(&theirs2)
    );
    assert!(next::create_lock(&ours, &[]).is_err());
}

#[test]
fn scaffolds_match() {
    let (ours, theirs) = both(VALID);
    for (lang, legacy_lang) in [
        (next::ScaffoldLanguage::Rust, legacy::ScaffoldLanguage::Rust),
        (
            next::ScaffoldLanguage::Python,
            legacy::ScaffoldLanguage::Python,
        ),
        (next::ScaffoldLanguage::C, legacy::ScaffoldLanguage::C),
        (
            next::ScaffoldLanguage::TypeScript,
            legacy::ScaffoldLanguage::TypeScript,
        ),
    ] {
        let a: Vec<_> = next::scaffold_files(&ours, lang)
            .into_iter()
            .map(|f| (f.relative_path, f.content))
            .collect();
        let b: Vec<_> = theirs
            .scaffold_files(legacy_lang)
            .into_iter()
            .map(|f| (f.relative_path, f.content))
            .collect();
        assert_eq!(a, b);
    }
}

#[test]
fn witness_output_goes_to_stderr_not_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let mut bp = both(VALID).0;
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

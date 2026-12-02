//! `bonsai-next lean` end to end: output formats, `--save` and `migrate`.

use std::path::Path;
use std::process::Command;

fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let p = dir.path().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

fn lean(root: &Path, args: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_bonsai-next"))
        .arg("lean")
        .args(args)
        .arg("--root")
        .arg(root)
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

const BODY: &str = "{\n    let a = 1;\n    let b = 2;\n    let c = a + b;\n    let d = c * 2;\n    let e = d - 1;\n    e\n}\n";

fn fixture() -> tempfile::TempDir {
    repo(&[
        ("Cargo.toml", "[package]\nname = \"p\"\n"),
        (
            "src/lib.rs",
            &format!("//! Lib.\npub mod a;\npub mod b;\n/// Doc.\npub fn one() -> i32 {BODY}"),
        ),
        (
            "src/a.rs",
            &format!("//! A.\n/// Doc.\npub fn two() -> i32 {BODY}"),
        ),
        ("src/b.rs", "//! B.\n"),
        ("x/LICENSE", "text\n"),
        ("y/LICENSE", "text\n"),
    ])
}

#[test]
fn json_findings_use_registered_rule_ids() {
    let dir = fixture();
    let (out, _, code) = lean(dir.path(), &["--format", "json"]);
    assert_eq!(code, 0);
    let doc: serde_json::Value = serde_json::from_str(&out).expect("stdout is one JSON document");
    assert_eq!(doc["tool"], "bonsai");
    let rules: Vec<&str> = doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule"].as_str().unwrap())
        .collect();
    for id in &rules {
        assert!(
            bonsai_arch_rules::lookup(id).is_some(),
            "unregistered rule {id}"
        );
    }
    for family in ["clone-function", "duplicate", "coverage-unmeasured"] {
        assert!(rules.contains(&family), "{family} missing from {rules:?}");
    }
}

#[test]
fn sarif_declares_exactly_the_registry() {
    let dir = fixture();
    let (out, _, _) = lean(dir.path(), &["--format", "sarif"]);
    let doc: serde_json::Value = serde_json::from_str(&out).unwrap();
    let declared: Vec<&str> = doc["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    let registry: Vec<&str> = bonsai_arch_rules::REGISTRY.iter().map(|r| r.id).collect();
    assert_eq!(declared, registry);
    for result in doc["runs"][0]["results"].as_array().unwrap() {
        assert!(declared.contains(&result["ruleId"].as_str().unwrap()));
    }
}

#[test]
fn text_discloses_coverage_instead_of_claiming_everything_measured() {
    let dir = fixture();
    let (out, _, _) = lean(dir.path(), &[]);
    assert!(out.contains("measured 0/1 packages"), "{out}");
    assert!(out.contains("unindexed: rust p"), "{out}");
    assert!(!out.contains("every signal measured"), "{out}");
    assert!(!out.to_lowercase().contains("sequester"), "{out}");
}

#[test]
fn save_keeps_notes_order_and_the_final_newline() {
    let dir = fixture();
    let old = "{\n  \"min_score\": 0.5,\n  \"max_dup_files\": 9,\n  \"_why_dups\": \"license copies\",\n  \"max_empty_dirs\": 9\n}\n";
    std::fs::write(dir.path().join("bonsai.lean.json"), old).unwrap();
    let (_, err, code) = lean(dir.path(), &["--save"]);
    assert_eq!(code, 0, "{err}");
    let saved = std::fs::read_to_string(dir.path().join("bonsai.lean.json")).unwrap();
    assert!(saved.ends_with("}\n"), "{saved:?}");
    let keys: Vec<&str> = saved
        .lines()
        .filter_map(|l| l.trim().split('"').nth(1))
        .collect();
    assert_eq!(
        keys,
        [
            "min_score",
            "max_dup_files",
            "_why_dups",
            "max_empty_dirs",
            "max_clone_copies"
        ]
    );
    assert!(saved.contains("\"max_dup_files\": 1"), "{saved}");
    assert!(saved.contains("\"max_clone_copies\": 1"), "{saved}");
}

#[test]
fn migrate_prints_every_raise_and_dry_run_writes_nothing() {
    let dir = fixture();
    let old = "{\n  \"min_score\": 1.0,\n  \"max_dup_files\": 0,\n  \"_note\": \"kept\",\n  \"max_empty_dirs\": 0\n}\n";
    std::fs::write(dir.path().join("bonsai.lean.json"), old).unwrap();
    let (out, _, code) = lean(dir.path(), &["migrate", "--dry-run"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("max_dup_files") && out.contains("RAISES"),
        "{out}"
    );
    assert!(out.contains("2 ceiling(s) would loosen"), "{out}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("bonsai.lean.json")).unwrap(),
        old
    );
    let (_, _, code) = lean(dir.path(), &["migrate"]);
    assert_eq!(code, 0);
    let written = std::fs::read_to_string(dir.path().join("bonsai.lean.json")).unwrap();
    assert!(written.contains("\"_note\": \"kept\""), "{written}");
    assert!(written.contains("\"max_clone_copies\": 1"), "{written}");
}

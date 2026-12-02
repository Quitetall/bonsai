//! The fact graph must match Bonsai 0.x's: the same facts, snapshot ids, query results,
//! exports and GraphQL responses, and a database either side wrote must open on the other.
//! Set `BONSAI_COMPAT_SCIP=<index>` to also compare a real repository's index.

use bonsai::facts::{BqlQuery as OldQuery, FactStore as OldStore, SqliteFactStore as OldSqlite};
use bonsai_arch_facts::{
    facts_from_blueprint, facts_from_scip, BqlQuery, FactStore, SqliteFactStore,
};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

const BLUEPRINT: &str = r#"[blueprint]
id = "pipeline.v1"
[[slot]]
id = "ingest"
[[slot]]
id = "process"
[[slot]]
id = "sink"
[[port]]
id = "records"
slot = "ingest"
direction = "output"
schema = "Records/v1"
[[port]]
id = "input"
slot = "process"
direction = "input"
schema = "Records/v1"
[[port]]
id = "out"
slot = "process"
direction = "output"
schema = "Rows/v1"
[[port]]
id = "rows"
slot = "sink"
direction = "input"
schema = "Rows/v1"
[[flow]]
from = "records"
to = "input"
[[flow]]
from = "out"
to = "rows"
[[implementation]]
id = "fast"
slots = ["ingest", "process"]
"#;

fn json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

fn layered() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/compat/fixtures/layered/index.scip")
}

/// Legacy and new facts for `index`, as JSON.
fn scip_facts(path: &Path) -> (Value, Value) {
    let bytes = std::fs::read(path).unwrap();
    let digest = format!("b3:{}", blake3::hash(&bytes).to_hex());
    let old_graph = bonsai::scip::CodeGraph::from_file(path).unwrap();
    let new_index = bonsai_arch_scip::load(&[path.to_path_buf()]).unwrap();
    (
        json(&bonsai::facts::facts_from_scip(
            &old_graph,
            "index.scip",
            &digest,
        )),
        json(&facts_from_scip(&new_index, "index.scip", &digest)),
    )
}

/// Both stores over the same facts, then every observable compared.
fn compare_stores(old_facts: &Value, new_facts: &Value, queries: &[String]) {
    assert_eq!(old_facts, new_facts, "facts");
    let old_facts: Vec<bonsai::facts::Fact> = serde_json::from_value(old_facts.clone()).unwrap();
    let new_facts: Vec<bonsai_arch_facts::Fact> =
        serde_json::from_value(new_facts.clone()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let old = OldSqlite::open(dir.path().join("old.db")).unwrap();
    let new = SqliteFactStore::open(dir.path().join("new.db")).unwrap();

    let old_snap = old.create_snapshot(None, &old_facts).unwrap();
    let new_snap = new.create_snapshot(None, &new_facts).unwrap();
    assert_eq!(json(&old_snap), json(&new_snap), "snapshot");
    let old_child = old.create_snapshot(Some(&old_snap.id), &old_facts).unwrap();
    let new_child = new.create_snapshot(Some(&new_snap.id), &new_facts).unwrap();
    assert_eq!(json(&old_child), json(&new_child), "child snapshot");
    old.set_ref("main", &old_snap.id).unwrap();
    new.set_ref("main", &new_snap.id).unwrap();

    assert_eq!(
        json(&old.facts(&old_snap.id).unwrap()),
        json(&new.facts(&new_snap.id).unwrap()),
        "export"
    );
    for text in queries {
        let old_result = old
            .query(&old_snap.id, &OldQuery::parse(text).unwrap())
            .unwrap();
        let new_result = new
            .query(&new_snap.id, &BqlQuery::parse(text).unwrap())
            .unwrap();
        assert_eq!(json(&old_result), json(&new_result), "query {text}");
    }

    // A database legacy wrote opens and answers on the new store, and the reverse.
    drop((old, new));
    let reopened = SqliteFactStore::open(dir.path().join("old.db")).unwrap();
    let id = reopened.resolve_snapshot("main").unwrap();
    assert_eq!(id, old_snap.id);
    assert_eq!(json(&reopened.facts(&id).unwrap()), json(&old_facts));
    for text in queries {
        let from_old_db = reopened
            .query(&id, &BqlQuery::parse(text).unwrap())
            .unwrap();
        let old_again = OldSqlite::open(dir.path().join("old.db")).unwrap();
        let expect = old_again
            .query(&id, &OldQuery::parse(text).unwrap())
            .unwrap();
        assert_eq!(json(&from_old_db), json(&expect), "legacy db, query {text}");
    }
    let old_reads_new = OldSqlite::open(dir.path().join("new.db")).unwrap();
    assert_eq!(old_reads_new.resolve_snapshot("main").unwrap(), new_snap.id);
    assert_eq!(
        json(&old_reads_new.facts(&new_snap.id).unwrap()),
        json(&new_facts)
    );
}

/// IMPACT and DEPENDENCIES at several depths over entities `facts` mention.
fn queries_for(facts: &Value, limit: usize) -> Vec<String> {
    let mut entities: Vec<String> = Vec::new();
    for fact in facts.as_array().unwrap() {
        if fact["predicate"] == "depends-on" {
            entities.push(fact["subject"].as_str().unwrap().to_owned());
            entities.push(fact["object"]["value"].as_str().unwrap().to_owned());
        }
    }
    // Symbol ids contain spaces and cannot be written in BQL; file entities can.
    entities.retain(|entity| !entity.contains(char::is_whitespace));
    entities.sort();
    entities.dedup();
    // Spread the picks across the sorted set so file and symbol entities both appear.
    let step = (entities.len() / limit).max(1);
    let mut out = Vec::new();
    for entity in entities.iter().step_by(step).take(limit) {
        for depth in [1, 2, 5, 64] {
            out.push(format!("IMPACT {entity} DEPTH {depth}"));
            out.push(format!("dependencies {entity} depth {depth}"));
        }
    }
    out
}

#[test]
fn blueprint_facts_store_and_queries_match() {
    let old = bonsai::blueprint::Blueprint::from_toml(BLUEPRINT).unwrap();
    let new: bonsai_arch_config::Blueprint = toml::from_str(BLUEPRINT).unwrap();
    let old_facts = json(&bonsai::facts::facts_from_blueprint(
        &old,
        "arch/pipeline.toml",
    ));
    let new_facts = json(&facts_from_blueprint(&new, "arch/pipeline.toml"));
    assert!(old_facts.as_array().unwrap().len() >= 8);
    let queries = vec![
        "IMPACT pipeline.v1#slot/ingest DEPTH 1".to_owned(),
        "IMPACT pipeline.v1#slot/ingest DEPTH 2".to_owned(),
        "IMPACT pipeline.v1#slot/ingest DEPTH 64".to_owned(),
        "DEPENDENCIES pipeline.v1#slot/sink DEPTH 1".to_owned(),
        "DEPENDENCIES pipeline.v1#slot/sink DEPTH 2".to_owned(),
        "DEPENDENCIES pipeline.v1#slot/sink DEPTH 3".to_owned(),
        "DEPENDENCIES nothing DEPTH 3".to_owned(),
    ];
    compare_stores(&old_facts, &new_facts, &queries);
}

#[test]
fn layered_scip_facts_store_and_queries_match() {
    let (old_facts, new_facts) = scip_facts(&layered());
    assert!(!old_facts.as_array().unwrap().is_empty());
    let mut queries = queries_for(&old_facts, 6);
    queries.push("IMPACT scip:file/src/core/helper.rs DEPTH 2".into());
    queries.push("DEPENDENCIES scip:file/src/app/mod.rs DEPTH 3".into());
    compare_stores(&old_facts, &new_facts, &queries);
}

#[test]
fn real_index_matches() {
    let Some(path) = std::env::var_os("BONSAI_COMPAT_SCIP").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_SCIP unset: skipping a real index");
        return;
    };
    let (old_facts, new_facts) = scip_facts(&path);
    eprintln!("real index: {} facts", old_facts.as_array().unwrap().len());
    let queries = queries_for(&old_facts, 4);
    compare_stores(&old_facts, &new_facts, &queries);
}

#[test]
fn bql_errors_match() {
    for text in [
        "",
        "IMPACT x",
        "IMPACT x DEPTH",
        "IMPACT x DEPTH 0",
        "IMPACT x DEPTH 65",
        "IMPACT x DEPTH many",
        "SIDEWAYS x DEPTH 1",
        "IMPACT x LEVEL 1",
    ] {
        let old = OldQuery::parse(text).unwrap_err().to_string();
        let new = BqlQuery::parse(text).unwrap_err().to_string();
        // anyhow's `to_string` shows only the outermost context, ours flattens the chain.
        assert!(
            new.starts_with(&old),
            "{text:?}: legacy {old:?}, new {new:?}"
        );
    }
    assert!(BqlQuery::parse("impact a DEPTH 64").is_ok());
}

#[test]
fn graphql_responses_match() {
    let dir = tempfile::tempdir().unwrap();
    let (old_facts, new_facts) = scip_facts(&layered());
    let old_facts: Vec<bonsai::facts::Fact> = serde_json::from_value(old_facts).unwrap();
    let new_facts: Vec<bonsai_arch_facts::Fact> = serde_json::from_value(new_facts).unwrap();
    let old = OldSqlite::open(dir.path().join("old.db")).unwrap();
    let new = SqliteFactStore::open(dir.path().join("new.db")).unwrap();
    let snap = old.create_snapshot(None, &old_facts).unwrap();
    old.set_ref("main", &snap.id).unwrap();
    let snap = new.create_snapshot(None, &new_facts).unwrap();
    new.set_ref("main", &snap.id).unwrap();
    drop((old, new));

    for query in [
        r#"{ impact(entity: "scip:file/src/core/helper.rs", depth: 2) { entities factCount } }"#,
        r#"{ dependencies(entity: "scip:file/src/app/mod.rs", depth: 3) { entities factCount } }"#,
        r#"{ impact(entity: "x", depth: 99) { entities } }"#,
        r#"{ impact(entity: "x", depth: 1, snapshot: "nope") { entities } }"#,
        "{ nonsense }",
        "not graphql",
    ] {
        let old = bonsai::graphql::execute_query(
            OldSqlite::open(dir.path().join("old.db")).unwrap(),
            query,
        );
        let new = bonsai_arch_facts::execute_query(
            SqliteFactStore::open(dir.path().join("new.db")).unwrap(),
            query,
        );
        assert_eq!(
            serde_json::to_string(&old).unwrap(),
            serde_json::to_string(&new).unwrap(),
            "{query}"
        );
    }
}

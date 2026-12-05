//! The fact graph: facts, snapshot ids, query results, exports and GraphQL responses, and a
//! database written once must reopen and answer the same.
//! Set `BONSAI_COMPAT_SCIP=<index>` to also compare a real repository's index.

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

/// Facts for `index`, as JSON.
fn scip_facts(path: &Path) -> Value {
    let bytes = std::fs::read(path).unwrap();
    let digest = format!("b3:{}", blake3::hash(&bytes).to_hex());
    let index = bonsai_arch_scip::load(&[path.to_path_buf()]).unwrap();
    json(&facts_from_scip(&index, "index.scip", &digest))
}

/// Store the facts, then check snapshots, refs, export, queries and reopening.
fn check_store(facts: &Value, queries: &[String]) {
    let facts: Vec<bonsai_arch_facts::Fact> = serde_json::from_value(facts.clone()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteFactStore::open(dir.path().join("new.db")).unwrap();

    let snap = store.create_snapshot(None, &facts).unwrap();
    let again = store.create_snapshot(None, &facts).unwrap();
    assert_eq!(snap.id, again.id, "snapshot ids are content-addressed");
    let child = store.create_snapshot(Some(&snap.id), &facts).unwrap();
    assert_ne!(child.id, snap.id, "a child snapshot has its own id");
    store.set_ref("main", &snap.id).unwrap();

    assert_eq!(
        json(&store.facts(&snap.id).unwrap()),
        json(&facts),
        "export"
    );
    let mut results = Vec::new();
    for text in queries {
        let result = store
            .query(&snap.id, &BqlQuery::parse(text).unwrap())
            .unwrap_or_else(|e| panic!("query {text}: {e}"));
        results.push(json(&result));
    }

    // A database the store wrote opens again and answers the same.
    drop(store);
    let reopened = SqliteFactStore::open(dir.path().join("new.db")).unwrap();
    let id = reopened.resolve_snapshot("main").unwrap();
    assert_eq!(id, snap.id);
    assert_eq!(json(&reopened.facts(&id).unwrap()), json(&facts));
    for (text, before) in queries.iter().zip(&results) {
        let result = reopened
            .query(&id, &BqlQuery::parse(text).unwrap())
            .unwrap();
        assert_eq!(&json(&result), before, "reopened, query {text}");
    }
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
fn blueprint_facts_store_and_queries() {
    let bp: bonsai_arch_config::Blueprint = toml::from_str(BLUEPRINT).unwrap();
    let facts = json(&facts_from_blueprint(&bp, "arch/pipeline.toml"));
    assert!(facts.as_array().unwrap().len() >= 8);
    let queries = vec![
        "IMPACT pipeline.v1#slot/ingest DEPTH 1".to_owned(),
        "IMPACT pipeline.v1#slot/ingest DEPTH 2".to_owned(),
        "IMPACT pipeline.v1#slot/ingest DEPTH 64".to_owned(),
        "DEPENDENCIES pipeline.v1#slot/sink DEPTH 1".to_owned(),
        "DEPENDENCIES pipeline.v1#slot/sink DEPTH 2".to_owned(),
        "DEPENDENCIES pipeline.v1#slot/sink DEPTH 3".to_owned(),
        "DEPENDENCIES nothing DEPTH 3".to_owned(),
    ];
    check_store(&facts, &queries);
}

#[test]
fn layered_scip_facts_store_and_queries() {
    let facts = scip_facts(&layered());
    assert!(!facts.as_array().unwrap().is_empty());
    let mut queries = queries_for(&facts, 6);
    queries.push("IMPACT scip:file/src/core/helper.rs DEPTH 2".into());
    queries.push("DEPENDENCIES scip:file/src/app/mod.rs DEPTH 3".into());
    check_store(&facts, &queries);
}

#[test]
fn real_index_stores_and_queries() {
    let Some(path) = std::env::var_os("BONSAI_COMPAT_SCIP").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_SCIP unset: skipping a real index");
        return;
    };
    let facts = scip_facts(&path);
    eprintln!("real index: {} facts", facts.as_array().unwrap().len());
    let queries = queries_for(&facts, 4);
    check_store(&facts, &queries);
}

#[test]
fn bql_rejects_malformed_queries() {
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
        assert!(BqlQuery::parse(text).is_err(), "{text:?} should not parse");
    }
    assert!(BqlQuery::parse("impact a DEPTH 64").is_ok());
}

#[test]
fn graphql_responses() {
    let dir = tempfile::tempdir().unwrap();
    let facts: Vec<bonsai_arch_facts::Fact> =
        serde_json::from_value(scip_facts(&layered())).unwrap();
    let store = SqliteFactStore::open(dir.path().join("new.db")).unwrap();
    let snap = store.create_snapshot(None, &facts).unwrap();
    store.set_ref("main", &snap.id).unwrap();
    drop(store);

    let run = |query: &str| {
        let response = bonsai_arch_facts::execute_query(
            SqliteFactStore::open(dir.path().join("new.db")).unwrap(),
            query,
        );
        serde_json::to_string(&response).unwrap()
    };
    for query in [
        r#"{ impact(entity: "scip:file/src/core/helper.rs", depth: 2) { entities factCount } }"#,
        r#"{ dependencies(entity: "scip:file/src/app/mod.rs", depth: 3) { entities factCount } }"#,
    ] {
        let out = run(query);
        assert!(!out.contains("\"errors\""), "{query}: {out}");
        assert!(out.contains("factCount"), "{query}: {out}");
    }
    for query in [
        r#"{ impact(entity: "x", depth: 99) { entities } }"#,
        r#"{ impact(entity: "x", depth: 1, snapshot: "nope") { entities } }"#,
        "{ nonsense }",
        "not graphql",
    ] {
        let out = run(query);
        assert!(out.contains("\"errors\""), "{query}: {out}");
    }
}

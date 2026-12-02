//! The SQLite fact store: snapshots, refs and BQL evaluation.

use crate::{BqlQuery, Error, Fact, FactObject, QueryResult, Result, Snapshot, Traversal};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::Mutex;

/// Storage and querying of fact snapshots.
pub trait FactStore {
    /// Stores the distinct `facts` as a snapshot on `parent_id`; storing the same facts and
    /// parent again returns the same snapshot.
    fn create_snapshot(&self, parent_id: Option<&str>, facts: &[Fact]) -> Result<Snapshot>;
    /// Every fact of a snapshot, in canonical order.
    fn facts(&self, snapshot_id: &str) -> Result<Vec<Fact>>;
    /// Evaluates a BQL query against a snapshot.
    fn query(&self, snapshot_id: &str, query: &BqlQuery) -> Result<QueryResult>;
    /// Points the ref `name` at a snapshot.
    fn set_ref(&self, name: &str, snapshot_id: &str) -> Result<()>;
    /// Resolves a ref name or a snapshot id to a snapshot id.
    fn resolve_snapshot(&self, id_or_ref: &str) -> Result<String>;
}

/// A [`FactStore`] in one SQLite file.
pub struct SqliteFactStore {
    connection: Mutex<Connection>,
}

impl SqliteFactStore {
    /// Opens (creating if needed) the database at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open(path)?;
        connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS snapshots (
                 id TEXT PRIMARY KEY,
                 parent_id TEXT,
                 fact_count INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS facts (
                 snapshot_id TEXT NOT NULL REFERENCES snapshots(id),
                 ordinal INTEGER NOT NULL,
                 payload TEXT NOT NULL,
                 PRIMARY KEY (snapshot_id, ordinal)
             );
             CREATE INDEX IF NOT EXISTS facts_snapshot ON facts(snapshot_id);
             CREATE TABLE IF NOT EXISTS snapshot_refs (
                 name TEXT PRIMARY KEY,
                 snapshot_id TEXT NOT NULL REFERENCES snapshots(id)
             );",
        )?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| Error::new("fact database mutex poisoned"))
    }
}

impl FactStore for SqliteFactStore {
    fn create_snapshot(&self, parent_id: Option<&str>, facts: &[Fact]) -> Result<Snapshot> {
        let canonical: BTreeSet<Fact> = facts.iter().cloned().collect();
        let canonical: Vec<Fact> = canonical.into_iter().collect();
        let bytes = serde_json::to_vec(&(parent_id, &canonical))?;
        let id = format!("b3:{}", blake3::hash(&bytes).to_hex());
        let snapshot = Snapshot {
            id: id.clone(),
            parent_id: parent_id.map(str::to_owned),
            fact_count: canonical.len(),
        };
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let exists: bool = transaction
            .query_row("SELECT 1 FROM snapshots WHERE id = ?1", [&id], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if !exists {
            transaction.execute(
                "INSERT INTO snapshots(id, parent_id, fact_count) VALUES (?1, ?2, ?3)",
                params![id, parent_id, canonical.len() as i64],
            )?;
            for (ordinal, fact) in canonical.iter().enumerate() {
                transaction.execute(
                    "INSERT INTO facts(snapshot_id, ordinal, payload) VALUES (?1, ?2, ?3)",
                    params![snapshot.id, ordinal as i64, serde_json::to_string(fact)?],
                )?;
            }
        }
        transaction.commit()?;
        Ok(snapshot)
    }

    fn facts(&self, snapshot_id: &str) -> Result<Vec<Fact>> {
        let connection = self.connection()?;
        let known: bool = connection
            .query_row(
                "SELECT 1 FROM snapshots WHERE id = ?1",
                [snapshot_id],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !known {
            return Err(Error::new(format!("unknown fact snapshot '{snapshot_id}'")));
        }
        let mut statement = connection
            .prepare("SELECT payload FROM facts WHERE snapshot_id = ?1 ORDER BY ordinal")?;
        let rows = statement.query_map([snapshot_id], |row| row.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }

    fn query(&self, snapshot_id: &str, query: &BqlQuery) -> Result<QueryResult> {
        let facts = self.facts(snapshot_id)?;
        let mut adjacency: BTreeMap<&str, Vec<(&str, &Fact)>> = BTreeMap::new();
        for fact in &facts {
            if fact.predicate != "depends-on" {
                continue;
            }
            let FactObject::Entity(object) = &fact.object else {
                continue;
            };
            let (from, to) = match query.traversal {
                Traversal::Dependencies => (fact.subject.as_str(), object.as_str()),
                Traversal::Impact => (object.as_str(), fact.subject.as_str()),
            };
            adjacency.entry(from).or_default().push((to, fact));
        }
        for edges in adjacency.values_mut() {
            edges.sort_by(|a, b| a.0.cmp(b.0));
        }

        let mut queue = VecDeque::from([(query.entity.as_str(), 0usize)]);
        let mut seen = BTreeSet::from([query.entity.as_str()]);
        let mut entities = Vec::new();
        let mut supporting = BTreeSet::new();
        while let Some((entity, depth)) = queue.pop_front() {
            if depth == query.depth {
                continue;
            }
            for &(next, fact) in adjacency.get(entity).into_iter().flatten() {
                supporting.insert(fact.clone());
                if seen.insert(next) {
                    entities.push(next.to_owned());
                    queue.push_back((next, depth + 1));
                }
            }
        }
        Ok(QueryResult {
            entities,
            supporting_facts: supporting.into_iter().collect(),
        })
    }

    fn set_ref(&self, name: &str, snapshot_id: &str) -> Result<()> {
        if name.is_empty()
            || !name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        {
            return Err(Error::new(
                "snapshot ref must use only letters, digits, '.', '-', or '_'",
            ));
        }
        let connection = self.connection()?;
        connection.execute(
            "INSERT INTO snapshot_refs(name, snapshot_id) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET snapshot_id = excluded.snapshot_id",
            params![name, snapshot_id],
        )?;
        Ok(())
    }

    fn resolve_snapshot(&self, id_or_ref: &str) -> Result<String> {
        let connection = self.connection()?;
        if let Some(id) = connection
            .query_row(
                "SELECT snapshot_id FROM snapshot_refs WHERE name = ?1",
                [id_or_ref],
                |row| row.get(0),
            )
            .optional()?
        {
            return Ok(id);
        }
        let exists = connection
            .query_row(
                "SELECT id FROM snapshots WHERE id = ?1",
                [id_or_ref],
                |row| row.get(0),
            )
            .optional()?;
        exists.ok_or_else(|| Error::new(format!("unknown snapshot or ref '{id_or_ref}'")))
    }
}

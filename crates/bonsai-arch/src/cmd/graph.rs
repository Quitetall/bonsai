//! `bonsai graph`: build and query immutable, provenance-bearing fact snapshots.

use bonsai_arch_blueprint as bp;
use bonsai_arch_config::Blueprint;
use bonsai_arch_facts::{
    facts_from_blueprint, facts_from_scip, BqlQuery, FactStore, SqliteFactStore,
};
use bonsai_arch_scip::{freshness, Freshness};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Extensions of the source files an index must not be older than.
const SOURCE_EXTENSIONS: &[&str] = &[
    "rs", "py", "c", "h", "cc", "cpp", "hpp", "go", "java", "kt", "kts", "ts", "tsx", "js", "jsx",
    "proto",
];

/// `bonsai graph` subcommands.
#[derive(clap::Subcommand)]
pub enum Action {
    /// Create an immutable fact snapshot from one or more architecture blueprints.
    Snapshot {
        #[arg(long, default_value = ".bonsai/facts.db")]
        db: PathBuf,
        #[arg(long)]
        blueprint: Vec<PathBuf>,
        /// SCIP compiler index to normalize into symbol and file dependency facts (repeatable).
        #[arg(long)]
        scip: Vec<PathBuf>,
        /// Discover conventional blueprints and SCIP indices under the graph root.
        #[arg(long)]
        discover: bool,
        /// When SCIP indices exist, fail if any tracked source is newer than an index.
        #[arg(long, requires = "discover")]
        require_fresh_scip: bool,
        #[arg(long)]
        parent: Option<String>,
        #[arg(long = "ref", default_value = "main")]
        reference: String,
    },
    /// Run a bounded Bonsai Query Language dependency or impact query.
    Query {
        #[arg(long, default_value = ".bonsai/facts.db")]
        db: PathBuf,
        #[arg(long, default_value = "main")]
        snapshot: String,
        #[arg(long)]
        bql: String,
    },
    /// Export all typed facts in a snapshot as JSON.
    Export {
        #[arg(long, default_value = ".bonsai/facts.db")]
        db: PathBuf,
        #[arg(long, default_value = "main")]
        snapshot: String,
    },
    /// Execute a read-only GraphQL query over the deterministic fact graph.
    Graphql {
        #[arg(long, default_value = ".bonsai/facts.db")]
        db: PathBuf,
        #[arg(long)]
        query: String,
    },
}

/// Runs one graph subcommand against the graph at `root`.
pub fn run(root: &Path, action: Action) -> Result<()> {
    match action {
        Action::Snapshot {
            db,
            mut blueprint,
            mut scip,
            discover,
            require_fresh_scip,
            parent,
            reference,
        } => {
            if discover {
                let (found_blueprints, found_scip) = discover_inputs(root);
                blueprint.extend(found_blueprints);
                scip.extend(found_scip);
                blueprint.sort();
                blueprint.dedup();
                scip.sort();
                scip.dedup();
            }
            if require_fresh_scip && !scip.is_empty() {
                require_fresh_indices(root, &scip)?;
            }
            if blueprint.is_empty() && scip.is_empty() {
                return Err(
                    "graph snapshot needs --discover or at least one --blueprint/--scip input"
                        .into(),
                );
            }
            let store = open_store(&rooted(root, db))?;
            let parent_id = parent
                .as_deref()
                .map(|value| store.resolve_snapshot(value))
                .transpose()?;
            let mut facts = Vec::new();
            for path in blueprint {
                let path = rooted(root, path);
                let value = Blueprint::load(&path)?;
                let errors = bp::validate(&value);
                if !errors.is_empty() {
                    return Err(format!("invalid blueprint:\n- {}", errors.join("\n- ")).into());
                }
                let locator = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
                facts.extend(facts_from_blueprint(&value, &locator));
            }
            for path in scip {
                let path = rooted(root, path);
                let bytes = std::fs::read(&path)
                    .map_err(|e| format!("reading SCIP index {}: {e}", path.display()))?;
                let digest = format!("b3:{}", blake3::hash(&bytes).to_hex());
                let index = bonsai_arch_scip::load_under(root, std::slice::from_ref(&path))
                    .map_err(|e| {
                        format!("parsing SCIP index {}: {}", e.path.display(), e.message)
                    })?;
                let locator = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
                facts.extend(facts_from_scip(&index, &locator, &digest));
            }
            let snapshot = store.create_snapshot(parent_id.as_deref(), &facts)?;
            store.set_ref(&reference, &snapshot.id)?;
            println!("{}", serde_json::to_string_pretty(&snapshot)?);
        }
        Action::Query { db, snapshot, bql } => {
            let store = open_store(&rooted(root, db))?;
            let snapshot = store.resolve_snapshot(&snapshot)?;
            let query = BqlQuery::parse(&bql)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&store.query(&snapshot, &query)?)?
            );
        }
        Action::Export { db, snapshot } => {
            let store = open_store(&rooted(root, db))?;
            let snapshot = store.resolve_snapshot(&snapshot)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&store.facts(&snapshot)?)?
            );
        }
        Action::Graphql { db, query } => {
            let store = open_store(&rooted(root, db))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&bonsai_arch_facts::execute_query(store, &query))?
            );
        }
    }
    Ok(())
}

fn open_store(path: &Path) -> Result<SqliteFactStore> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating fact database directory {}: {e}", parent.display()))?;
    }
    SqliteFactStore::open(path)
        .map_err(|e| format!("opening fact database {}: {e}", path.display()).into())
}

/// `path` as given when absolute or already under `root`, else joined onto `root`.
fn rooted(root: &Path, path: PathBuf) -> PathBuf {
    if path.is_absolute() || path.starts_with(root) {
        path
    } else {
        root.join(path)
    }
}

/// The conventional blueprints and SCIP indexes of a repository, sorted.
fn discover_inputs(root: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let with_extension = |dir: PathBuf, extension: &str| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|value| value.to_str()) == Some(extension))
            .collect()
    };
    let mut blueprints = BTreeSet::new();
    let root_blueprint = root.join("bonsai.blueprint.toml");
    if root_blueprint.is_file() {
        blueprints.insert(root_blueprint);
    }
    blueprints.extend(with_extension(root.join(".bonsai/blueprints"), "toml"));

    let mut scip = BTreeSet::new();
    for candidate in [root.join("index.scip"), root.join(".bonsai/index.scip")] {
        if candidate.is_file() {
            scip.insert(candidate);
        }
    }
    scip.extend(with_extension(root.join(".bonsai/indexes"), "scip"));
    (blueprints.into_iter().collect(), scip.into_iter().collect())
}

/// Fails when a source file git tracks (or would track) is newer than any of `indices`.
fn require_fresh_indices(root: &Path, indices: &[PathBuf]) -> Result<()> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .output()
        .map_err(|e| format!("listing tracked files for SCIP freshness: {e}"))?;
    if !output.status.success() {
        return Err("cannot verify SCIP freshness because git ls-files failed".into());
    }
    let sources: Vec<String> = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .filter(|path| {
            Path::new(path)
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|ext| SOURCE_EXTENSIONS.contains(&ext))
        })
        .collect();
    let paths: Vec<PathBuf> = indices.iter().map(|i| rooted(root, i.clone())).collect();
    match freshness(root, &paths, &sources)
        .map_err(|e| format!("reading metadata for SCIP freshness: {e}"))?
    {
        Freshness::Fresh => Ok(()),
        Freshness::Stale { index, source } => Err(format!(
            "SCIP index '{}' is stale: tracked source '{source}' is newer; regenerate compiler indices before querying current code facts",
            index.display()
        )
        .into()),
    }
}

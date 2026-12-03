//! `bonsai index`: statistics of the repository's SCIP indexes.

use super::dead::dead_symbols;
use bonsai_arch_scip::{discover, load_under};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai index`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Path to one `.scip` file (default: every index under the root).
    #[arg(long)]
    scip: Option<PathBuf>,
    /// Generate the indexes first: `rust-analyzer scip` for every Cargo workspace in the
    /// repository, written to `.bonsai/indexes/rust-<dir>.scip`.
    #[arg(long)]
    generate: bool,
    /// Workspaces indexed at once by `--generate`.
    #[arg(long, default_value_t = 2)]
    jobs: usize,
}

/// Runs `bonsai index`: symbols, reference edges, the most-referenced symbols and the
/// symbols unreachable from the public API.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let root = &args.root;
    if args.generate {
        let model = bonsai_arch_model::RepoModel::load(root)?;
        let manifests: Vec<&str> = model
            .files
            .iter()
            .map(String::as_str)
            .filter(|f| *f == "Cargo.toml" || f.ends_with("/Cargo.toml"))
            .collect();
        let workspaces = super::index_gen::workspace_roots(root, &manifests);
        if workspaces.is_empty() {
            return Err("no Cargo workspace to index (cargo metadata found none)".into());
        }
        println!(
            "bonsai index: generating {} workspace index(es), {} at a time",
            workspaces.len(),
            args.jobs.max(1)
        );
        let written = super::index_gen::generate(root, &workspaces, args.jobs)?;
        if written.is_empty() {
            return Err("rust-analyzer indexed no workspace".into());
        }
        println!(
            "bonsai index: wrote {} of {} index(es)",
            written.len(),
            workspaces.len()
        );
    }
    let indexes = match &args.scip {
        Some(path) => vec![path.clone()],
        None => discover(root),
    };
    if indexes.is_empty() {
        return Err(format!(
            "no *.scip index under {} — run with --generate, or point --scip at an index",
            root.display()
        )
        .into());
    }
    println!(
        "bonsai index: merging {} index(es) [{}]",
        indexes.len(),
        indexes
            .iter()
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let graph = load_under(root, &indexes)
        .map_err(|e| format!("parsing {} SCIP index(es): {e}", indexes.len()))?;
    let files: std::collections::BTreeSet<&String> =
        graph.symbols.values().map(|s| &s.file).collect();
    let edges: usize = graph.refs.values().map(|s| s.len()).sum();
    let dep_edges: usize = graph.file_deps.values().map(|s| s.len()).sum();
    println!(
        "bonsai index — {} symbols across {} files, {} ref edges, {} refs seen",
        graph.symbols.len(),
        files.len(),
        edges,
        graph.occurrences
    );
    println!("  file dependency edges: {dep_edges}");

    let mut fan_in: BTreeMap<&String, usize> = BTreeMap::new();
    for outs in graph.refs.values() {
        for o in outs {
            *fan_in.entry(o).or_default() += 1;
        }
    }
    let mut ranked: Vec<(&String, usize)> = fan_in.into_iter().collect();
    ranked.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("  top fan-in symbols:");
    for (id, n) in ranked.into_iter().take(8) {
        let name = graph
            .symbols
            .get(id)
            .map(|s| s.display_name.as_str())
            .filter(|s| !s.is_empty());
        println!("    {n:>3}×  {}", name.unwrap_or(id));
    }

    let dead = dead_symbols(&graph, root);
    println!("  dead (unreachable from pub API + main): {}", dead.len());
    for s in dead.iter().take(20) {
        let name = if s.display_name.is_empty() {
            "?"
        } else {
            &s.display_name
        };
        println!("    kind {:>2}  {}:{}  {name}", s.kind, s.file, s.line);
    }
    Ok(ExitCode::SUCCESS)
}

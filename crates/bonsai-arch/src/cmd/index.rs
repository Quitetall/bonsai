//! `bonsai index`: statistics of the repository's SCIP indexes.

use super::dead::dead_symbols;
use super::index_gen::Lang;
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
    /// Generate the indexes first, into `.bonsai/indexes/`: `rust-analyzer scip` for every
    /// Cargo workspace (`rust-<dir>.scip`), scip-python for every Python project
    /// (`python-<dir>.scip`) and scip-typescript for every TypeScript package with a tsconfig
    /// (`typescript-<dir>.scip`). scip-python and scip-typescript come from `PATH`, else a
    /// pinned release through `npx`. A package whose indexer cannot run stays unmeasured.
    #[arg(long)]
    generate: bool,
    /// Languages `--generate` indexes.
    #[arg(
        long,
        value_delimiter = ',',
        default_values_t = [Lang::Rust, Lang::Python, Lang::Typescript],
        value_enum
    )]
    lang: Vec<Lang>,
    /// Indexers run at once by `--generate`, across all languages.
    #[arg(long, default_value_t = 2)]
    jobs: usize,
}

/// Runs `bonsai index`: symbols, reference edges, the most-referenced symbols and the
/// symbols unreachable from the public API.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let root = &args.root;
    if args.generate {
        let model = bonsai_arch_model::RepoModel::load(root)?;
        let workspaces = if args.lang.contains(&Lang::Rust) {
            let manifests: Vec<&str> = model
                .files
                .iter()
                .map(String::as_str)
                .filter(|f| *f == "Cargo.toml" || f.ends_with("/Cargo.toml"))
                .collect();
            super::index_gen::workspace_roots(root, &manifests)
        } else {
            Vec::new()
        };
        let plan = super::index_gen::plan(root, &args.lang, &workspaces, &model);
        if plan.is_empty() {
            return Err(
                "nothing to index: no Cargo workspace, Python project or TypeScript \
                        package with a tsconfig for the selected --lang"
                    .into(),
            );
        }
        println!(
            "bonsai index: generating {} index(es), {} at a time",
            plan.len(),
            args.jobs.max(1)
        );
        let written = super::index_gen::generate(root, &plan, &args.lang, args.jobs)?;
        if written.is_empty() {
            return Err("no indexer produced an index".into());
        }
        println!(
            "bonsai index: wrote {} of {} index(es)",
            written.len(),
            plan.len()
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

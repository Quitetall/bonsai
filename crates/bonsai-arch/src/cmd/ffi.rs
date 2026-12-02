//! `bonsai ffi`: the Python to Rust boundary, PyO3 exports joined to Python imports.

use bonsai_arch_model::ffi::{ExportKind, FfiEdge, FfiGraph};
use bonsai_arch_model::RepoModel;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai ffi`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
}

/// Runs `bonsai ffi`: prints each stitched module with the Python sites that import it.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let model = RepoModel::load(&args.root)?;
    let graph = FfiGraph::build(&model);
    let modules = graph
        .exports
        .iter()
        .filter(|e| e.kind == ExportKind::Module)
        .count();
    println!(
        "bonsai ffi — {} PyO3 exports ({} module(s)), {} Python imports, {} stitched edge(s)",
        graph.exports.len(),
        modules,
        graph.imports.len(),
        graph.edges.len()
    );
    let mut by_module: BTreeMap<&str, Vec<&FfiEdge>> = BTreeMap::new();
    for edge in &graph.edges {
        by_module.entry(&edge.module).or_default().push(edge);
    }
    for (module, edges) in &by_module {
        let rust = edges.first().map_or("?", |e| e.rust_file.as_str());
        println!("\n  ⟷ {module}  (Rust: {rust})");
        for e in edges {
            let names = if e.names.is_empty() {
                "*".to_string()
            } else {
                e.names.join(", ")
            };
            println!("     {}:{}  imports [{names}]", e.py_file, e.py_line);
        }
    }
    if graph.edges.is_empty() {
        println!("  (no FFI boundary found — no #[pymodule] imported from Python under this root)");
    }
    Ok(ExitCode::SUCCESS)
}

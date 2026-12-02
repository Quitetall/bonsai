//! `[rules]` conformance: dependencies point down the declared layers, files live where they
//! are used, no dependency cycles (when forbidden), and growth stays bounded.
//!
//! Layering, placement and cycles read the file dependency graph: SCIP's (every indexed
//! language) and the Python, TypeScript and C/C++ imports. Without either, those rules cannot be judged; the gate then
//! says so with `coverage-unmeasured` instead of passing them.

use crate::registry::{
    ABSTRACTION_DEPTH, ABSTRACTION_LAYERS, CONFORMANCE_CYCLE, CONFORMANCE_LAYERING,
    CONFORMANCE_PLACEMENT, CONFORMANCE_SIZE, COVERAGE_UNMEASURED,
};
use bonsai_arch_config::Rules;
use bonsai_arch_core::{Finding, Location};
use bonsai_arch_model::RepoModel;
use std::collections::{BTreeMap, BTreeSet};

type Graph = BTreeMap<String, BTreeSet<String>>;

/// Findings for the model's `[rules]` block (none when it has none).
pub fn evaluate(model: &RepoModel) -> Vec<Finding> {
    let Some(rules) = &model.config.rules else {
        return Vec::new();
    };
    let mut out = Vec::new();
    bounded_growth(model, rules, &mut out);
    abstraction_bounds(model, rules, &mut out);
    let needs_graph = !rules.layers.is_empty() || rules.enforce_placement || rules.forbid_cycles;
    match needs_graph.then(|| model.dependency_graph()).flatten() {
        Some(graph) => {
            layering(model, &graph.edges, rules, &mut out);
            placement(&graph.edges, rules, &mut out);
            cycles(&graph.edges, rules, &mut out);
        }
        None if needs_graph => out.push(
            Finding::new(
                &COVERAGE_UNMEASURED,
                "layering, placement and cycle rules are declared but there is no dependency graph (no SCIP index, no Python, TypeScript or C/C++ sources), so they were not checked",
                Location::file("bonsai.toml"),
            )
            .with_fix("generate an index (e.g. `rust-analyzer scip .`) at the repository root or in .bonsai/indexes/"),
        ),
        None => {}
    }
    out
}

fn bounded_growth(model: &RepoModel, rules: &Rules, out: &mut Vec<Finding>) {
    if rules.max_files_per_dir == 0 {
        return;
    }
    let mut per_dir: BTreeMap<&str, usize> = BTreeMap::new();
    for file in &model.files {
        *per_dir.entry(dir_of(file)).or_default() += 1;
    }
    for (dir, count) in per_dir {
        if count > rules.max_files_per_dir {
            out.push(
                Finding::new(
                    &CONFORMANCE_SIZE,
                    format!(
                        "{count} files directly in this directory (ceiling {})",
                        rules.max_files_per_dir
                    ),
                    Location::file(if dir.is_empty() { "." } else { dir }),
                )
                .with_fix("split into sub-modules, or relocate files to their coupled home"),
            );
        }
    }
}

fn abstraction_bounds(model: &RepoModel, rules: &Rules, out: &mut Vec<Finding>) {
    if rules.max_layers > 0 && rules.layers.len() > rules.max_layers {
        out.push(
            Finding::new(
                &ABSTRACTION_LAYERS,
                format!(
                    "{} architecture layers declared (ceiling {}) — collapse levels; more layers is not more structure",
                    rules.layers.len(),
                    rules.max_layers
                ),
                Location::file("bonsai.toml"),
            )
            .with_fix("merge adjacent layers, or raise max_layers deliberately"),
        );
    }
    if rules.max_depth > 0 {
        // The root, each directory, then the file itself.
        let depth = model
            .files
            .iter()
            .map(|f| f.split('/').count() + 1)
            .max()
            .unwrap_or(1);
        if depth > rules.max_depth {
            out.push(
                Finding::new(
                    &ABSTRACTION_DEPTH,
                    format!(
                        "containment nested {depth} deep (ceiling {}) — flatten the tower of directories",
                        rules.max_depth
                    ),
                    Location::file(model.config.bonsai.root.clone()),
                )
                .with_fix("hoist over-nested modules up, or raise max_depth deliberately"),
            );
        }
    }
}

/// The index in `layers` of a file's layer: the `layer` facet of the nearest declared node
/// above it, following a node's declared `parent` where it has one.
fn layer_of(model: &RepoModel, layers: &[String], file: &str) -> Option<usize> {
    let nodes: BTreeMap<&str, &bonsai_arch_config::NodeSpec> = model
        .config
        .nodes
        .iter()
        .map(|n| (n.id.trim_end_matches('/'), n))
        .collect();
    let mut current = dir_of(file).to_string();
    let mut steps = 0;
    loop {
        steps += 1;
        if steps > 4096 {
            return None; // a parent cycle; tree-invariant reports it
        }
        let id = if current.is_empty() {
            "."
        } else {
            current.as_str()
        };
        let next = match nodes.get(id) {
            Some(node) => {
                if let Some(i) = node
                    .facets
                    .get("layer")
                    .and_then(|l| layers.iter().position(|x| x == l))
                {
                    return Some(i);
                }
                node.parent.clone()
            }
            None => None,
        };
        if id == "." && next.is_none() {
            return None;
        }
        current = match next {
            Some(parent) if parent == "." => String::new(),
            Some(parent) => parent,
            None => dir_of(&current).to_string(),
        };
    }
}

fn layering(model: &RepoModel, deps: &Graph, rules: &Rules, out: &mut Vec<Finding>) {
    if rules.layers.is_empty() {
        return;
    }
    for (from, tos) in deps {
        let Some(fi) = layer_of(model, &rules.layers, from) else {
            continue;
        };
        for to in tos {
            let Some(ti) = layer_of(model, &rules.layers, to) else {
                continue;
            };
            if ti > fi {
                out.push(
                    Finding::new(
                        &CONFORMANCE_LAYERING,
                        format!(
                            "{from} (layer '{}') depends UPWARD on {to} (layer '{}')",
                            rules.layers[fi], rules.layers[ti]
                        ),
                        Location::file(from.clone()),
                    )
                    .with_related(vec![Location::file(to.clone())])
                    .with_fix("invert the dependency, or move the shared code down a layer"),
                );
            }
        }
    }
}

fn placement(deps: &Graph, rules: &Rules, out: &mut Vec<Finding>) {
    if !rules.enforce_placement {
        return;
    }
    for m in bonsai_arch_scip::misplacements(deps) {
        let current = if m.current_dir.is_empty() {
            "the repo root"
        } else {
            m.current_dir.as_str()
        };
        out.push(
            Finding::new(
                &CONFORMANCE_PLACEMENT,
                format!(
                    "used only from {}/ — belongs there, not in {current}/",
                    m.suggested_dir
                ),
                Location::file(m.file.clone()),
            )
            .with_fix(format!("move {} into {}/", m.file, m.suggested_dir)),
        );
    }
}

/// Every cycle of the file graph is an error when the repository forbids cycles. Without
/// `forbid_cycles` the gate says nothing: module cycles inside one Rust crate are legal.
fn cycles(deps: &Graph, rules: &Rules, out: &mut Vec<Finding>) {
    if !rules.forbid_cycles {
        return;
    }
    for cycle in bonsai_arch_scip::cycles(deps) {
        let (head, rest) = cycle.split_first().expect("a cycle has at least two files");
        out.push(
            Finding::new(
                &CONFORMANCE_CYCLE,
                format!(
                    "dependency cycle among {} modules: {}",
                    cycle.len(),
                    cycle.join(" → ")
                ),
                Location::file(head.clone()),
            )
            .with_related(rest.iter().map(|f| Location::file(f.clone())).collect())
            .with_fix(
                "break the cycle: extract the shared piece to a lower layer, or invert one edge",
            ),
        );
    }
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(files: &[(&str, &str)]) -> RepoModel {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let m = RepoModel::load(dir.path()).unwrap();
        // Parse while the files exist.
        let _ = (m.rust(), m.python(), m.typescript(), m.cpp());
        m
    }

    fn ids(findings: &[Finding]) -> Vec<&str> {
        findings.iter().map(|f| f.rule.id).collect()
    }

    #[test]
    fn graph_rules_without_an_index_are_unmeasured_not_passed() {
        let m = model(&[("bonsai.toml", "[rules]\nlayers = [\"core\", \"app\"]\n")]);
        assert_eq!(ids(&evaluate(&m)), ["coverage-unmeasured"]);
        let m = model(&[("bonsai.toml", "[rules]\nmax_files_per_dir = 5\n")]);
        assert!(evaluate(&m).is_empty());
    }

    #[test]
    fn growth_bounds() {
        let m = model(&[
            ("bonsai.toml", "[rules]\nmax_files_per_dir = 2\nmax_depth = 3\nlayers = [\"a\", \"b\", \"c\"]\nmax_layers = 2\n"),
            ("d/x/1.rs", ""),
            ("d/x/2.rs", ""),
            ("d/x/3.rs", ""),
        ]);
        let f = evaluate(&m);
        assert_eq!(
            ids(&f),
            [
                "conformance-size",
                "abstraction-layers",
                "abstraction-depth",
                "coverage-unmeasured"
            ]
        );
        assert_eq!(f[0].location.file, "d/x");
    }

    #[test]
    fn layers_follow_declared_parents() {
        let m = model(&[(
            "bonsai.toml",
            "[rules]\nlayers = [\"core\", \"app\"]\n\n[[node]]\nid = \"libs\"\nfacets = { layer = \"core\" }\n\n[[node]]\nid = \"libs/ui\"\nparent = \"apps\"\n\n[[node]]\nid = \"apps\"\nfacets = { layer = \"app\" }\n",
        )]);
        let layers = ["core".to_string(), "app".to_string()];
        assert_eq!(layer_of(&m, &layers, "libs/codec/x.rs"), Some(0));
        assert_eq!(layer_of(&m, &layers, "libs/ui/x.rs"), Some(1));
        assert_eq!(layer_of(&m, &layers, "other/x.rs"), None);
    }

    #[test]
    fn python_imports_feed_the_graph_rules() {
        let m = model(&[
            ("bonsai.toml", "[rules]\nlayers = [\"core\", \"app\"]\nforbid_cycles = true\n\n[[node]]\nid = \"pkg/core\"\nfacets = { layer = \"core\" }\n\n[[node]]\nid = \"pkg/app\"\nfacets = { layer = \"app\" }\n"),
            ("pyproject.toml", "[project]\nname = \"pkg\"\n"),
            ("pkg/__init__.py", ""),
            ("pkg/core/__init__.py", ""),
            ("pkg/app/__init__.py", ""),
            ("pkg/core/base.py", "from pkg.app import ui\n"),
            ("pkg/app/ui.py", "from pkg.core import base\n"),
        ]);
        let f = evaluate(&m);
        assert_eq!(
            ids(&f),
            ["conformance-layering", "conformance-cycle"],
            "{f:?}"
        );
        assert_eq!(f[0].location.file, "pkg/core/base.py");
    }

    #[test]
    fn typescript_imports_feed_the_graph_rules() {
        let m = model(&[
            ("bonsai.toml", "[rules]\nlayers = [\"core\", \"app\"]\nforbid_cycles = true\n\n[[node]]\nid = \"src/core\"\nfacets = { layer = \"core\" }\n\n[[node]]\nid = \"src/app\"\nfacets = { layer = \"app\" }\n"),
            ("package.json", "{\"name\": \"app\"}"),
            ("src/core/base.ts", "import { ui } from '../app/ui';\nexport const base = 1;\n"),
            ("src/app/ui.ts", "import { base } from '../core/base';\nexport const ui = base;\n"),
        ]);
        let f = evaluate(&m);
        assert_eq!(
            ids(&f),
            ["conformance-layering", "conformance-cycle"],
            "{f:?}"
        );
        assert_eq!(f[0].location.file, "src/core/base.ts");
    }

    #[test]
    fn cpp_includes_feed_the_graph_rules() {
        let m = model(&[
            ("bonsai.toml", "[rules]\nlayers = [\"core\", \"app\"]\nforbid_cycles = true\n\n[[node]]\nid = \"src/core\"\nfacets = { layer = \"core\" }\n\n[[node]]\nid = \"src/app\"\nfacets = { layer = \"app\" }\n"),
            ("CMakeLists.txt", "project(app)\n"),
            ("src/core/base.h", "#include \"../app/ui.h\"\n#define BASE 1\n"),
            ("src/app/ui.h", "#include \"../core/base.h\"\n#define UI BASE\n"),
        ]);
        let f = evaluate(&m);
        assert_eq!(
            ids(&f),
            ["conformance-layering", "conformance-cycle"],
            "{f:?}"
        );
        assert_eq!(f[0].location.file, "src/core/base.h");
        assert!(m
            .dependency_graph()
            .unwrap()
            .sources
            .contains(&"cpp-includes"));
    }
}

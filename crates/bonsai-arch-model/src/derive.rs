//! Deriving `bonsai.toml` from the directory layout (`bonsai init`), and the facets (plane
//! and language) shown beside a node by `tree`.

use bonsai_arch_config::{Config, Meta, NodeSpec};
use std::collections::{BTreeMap, BTreeSet};

/// `docs` when any directory component of `path` is named `docs`, else `code`.
pub fn plane_of(path: &str) -> &'static str {
    if path.split('/').any(|part| part == "docs") {
        "docs"
    } else {
        "code"
    }
}

/// The language a file extension stands for, among the ones Bonsai names.
pub fn language_of_ext(path: &str) -> Option<&'static str> {
    let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
    match name.rsplit_once('.')?.1 {
        "rs" => Some("rust"),
        "py" => Some("python"),
        "md" => Some("markdown"),
        "toml" => Some("toml"),
        "c" | "h" => Some("c"),
        "cpp" | "hpp" | "cc" => Some("cpp"),
        _ => None,
    }
}

/// Each directory's dominant language among the files directly inside it. A tie goes to the
/// language that sorts last, as in Bonsai 0.1. Directories with no such file are absent.
pub fn dominant_languages(files: &[String]) -> BTreeMap<String, &'static str> {
    let mut counts: BTreeMap<&str, BTreeMap<&'static str, usize>> = BTreeMap::new();
    for file in files {
        let Some((dir, _)) = file.rsplit_once('/') else {
            continue;
        };
        if let Some(lang) = language_of_ext(file) {
            *counts.entry(dir).or_default().entry(lang).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .filter_map(|(dir, langs)| {
            let (lang, _) = langs.into_iter().max_by_key(|(_, n)| *n)?;
            Some((dir.to_string(), lang))
        })
        .collect()
}

/// The configuration `bonsai init` writes for the repository whose walked files are `files`:
/// one composite node per directory that holds a file, parented to its containing directory,
/// with the plane and dominant language as facets. Directories deeper than `max_depth` are
/// left out. `skip` extends the default skip list; the caller walked with the same list.
pub fn derive_config(files: &[String], skip: &[String], max_depth: Option<usize>) -> Config {
    let mut meta = Meta::default();
    for name in skip {
        if !meta.skip.contains(name) {
            meta.skip.push(name.clone());
        }
    }
    meta.max_init_depth = max_depth;
    let languages = dominant_languages(files);
    let mut dirs = BTreeSet::new();
    for file in files {
        let mut cur = file.as_str();
        while let Some((head, _)) = cur.rsplit_once('/') {
            if !dirs.insert(head.to_string()) {
                break;
            }
            cur = head;
        }
    }
    let nodes = dirs
        .into_iter()
        .filter(|dir| max_depth.is_none_or(|limit| dir.split('/').count() <= limit))
        .map(|dir| {
            let parent = dir
                .rsplit_once('/')
                .map_or_else(|| meta.root.clone(), |(head, _)| head.to_string());
            let plane = plane_of(&dir);
            let mut facets = BTreeMap::new();
            facets.insert("plane".to_string(), plane.to_string());
            if let Some(lang) = languages.get(&dir) {
                facets.insert("language".to_string(), (*lang).to_string());
            }
            NodeSpec {
                id: dir.clone(),
                kind: Some("composite".to_string()),
                plane: Some(plane.to_string()),
                parent: Some(parent),
                anchors: vec![dir],
                depends_on: Vec::new(),
                facets,
            }
        })
        .collect();
    Config {
        bonsai: meta,
        nodes,
        ..Config::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn one_node_per_directory_with_facets() {
        let cfg = derive_config(
            &files(&["a/b/c.rs", "a/d.py", "docs/x.md", "top.rs"]),
            &[],
            None,
        );
        let ids: Vec<_> = cfg.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["a", "a/b", "docs"]);
        assert_eq!(cfg.nodes[1].parent.as_deref(), Some("a"));
        assert_eq!(cfg.nodes[0].parent.as_deref(), Some("."));
        assert_eq!(cfg.nodes[2].plane.as_deref(), Some("docs"));
        assert_eq!(cfg.nodes[1].facets["language"], "rust");
    }

    #[test]
    fn depth_cap_and_tie_break() {
        let cfg = derive_config(&files(&["a/b/c/x.rs", "a/y.py", "a/z.rs"]), &[], Some(2));
        let ids: Vec<_> = cfg.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["a", "a/b"]);
        // one python, one rust: the later-sorting language wins the tie
        assert_eq!(cfg.nodes[0].facets["language"], "rust");
        assert_eq!(cfg.bonsai.max_init_depth, Some(2));
    }
}

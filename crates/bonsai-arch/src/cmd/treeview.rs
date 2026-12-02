//! What `tree` and `stat` share: the capability tree, its file counts and the facets shown
//! beside a node.

use bonsai_arch_config::NodeSpec;
use bonsai_arch_model::derive::{dominant_languages, language_of_ext, plane_of};
use bonsai_arch_model::{Kind, NodeId, RepoModel, Tree};
use std::collections::BTreeMap;

/// The file count of each subtree: an atom is 1, a composite the sum of its children.
pub fn file_counts(tree: &Tree) -> BTreeMap<NodeId, usize> {
    tree.fold(&|node, kids: &[usize]| match node.kind {
        Kind::Atom => 1,
        Kind::Composite => kids.iter().sum(),
    })
}

/// The last `/`-separated part of a node id.
pub fn leaf_name(id: &str) -> &str {
    id.rsplit_once('/').map_or(id, |(_, name)| name)
}

/// The plane and language of a node: from its declaration when it has one, else from where
/// the file or derived directory sits.
pub struct Facets<'a> {
    specs: BTreeMap<&'a str, &'a NodeSpec>,
    languages: BTreeMap<String, &'static str>,
}

impl<'a> Facets<'a> {
    /// The facets of `model`'s capability tree.
    pub fn new(model: &'a RepoModel) -> Self {
        Facets {
            specs: model
                .config
                .nodes
                .iter()
                .map(|n| (n.id.as_str(), n))
                .collect(),
            languages: dominant_languages(&model.files),
        }
    }

    /// The declaration of `id`, when `bonsai.toml` has one.
    pub fn spec(&self, id: &str) -> Option<&'a NodeSpec> {
        self.specs.get(id).copied()
    }

    /// `  [docs rust]` for a node in the docs plane and/or with a language, else empty.
    pub fn tag(&self, id: &str, kind: Kind) -> String {
        let (docs, language) = match (self.spec(id), kind) {
            (Some(spec), _) => (
                spec.plane.as_deref() == Some("docs"),
                spec.facets.get("language").map(String::as_str),
            ),
            (None, Kind::Atom) => (plane_of(id) == "docs", language_of_ext(id)),
            (None, Kind::Composite) => (plane_of(id) == "docs", self.languages.get(id).copied()),
        };
        let mut bits = Vec::new();
        if docs {
            bits.push("docs");
        }
        bits.extend(language);
        if bits.is_empty() {
            String::new()
        } else {
            format!("  [{}]", bits.join(" "))
        }
    }
}

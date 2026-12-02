//! Every rule id Bonsai can emit. A finding refers to one of these statics, so an id that is
//! not listed here cannot be emitted, and SARIF output describes exactly this list.

use bonsai_arch_core::{Category, RuleMeta, Scope, Severity};

macro_rules! rules {
    ($($name:ident = $id:literal, $category:ident, $severity:ident, $scope:ident, $summary:literal;)*) => {
        $(
            #[doc = $summary]
            pub static $name: RuleMeta = RuleMeta {
                id: $id,
                summary: $summary,
                category: Category::$category,
                default_severity: Severity::$severity,
                scope: Scope::$scope,
            };
        )*
        /// Every rule, in documentation order.
        pub static REGISTRY: &[&RuleMeta] = &[$(&$name),*];
    };
}

rules! {
    CONTRACT_ANCHOR = "contract-anchor", Architecture, Error, File,
        "A file that belongs to a contract's level does not implement the level's anchor trait.";
    CONTRACT_FORBID = "contract-forbid", Architecture, Error, File,
        "Source text that a contract forbids appears under the contract's path.";
    CONTRACT_SEAL = "contract-seal", Architecture, Error, Repo,
        "A trait or type that a contract seals no longer exists.";
    ABSTRACTION_PREMATURE = "abstraction-premature", Architecture, Warning, Repo,
        "A sealed trait has fewer than two implementations.";
    ABSTRACTION_LAYERS = "abstraction-layers", Architecture, Error, Repo,
        "More architecture layers are declared than `max_layers` allows.";
    ABSTRACTION_DEPTH = "abstraction-depth", Architecture, Error, Repo,
        "The capability tree nests deeper than `max_depth` allows.";
    CONFORMANCE_LAYERING = "conformance-layering", Architecture, Error, File,
        "A file depends on a file in a less stable (higher) layer.";
    CONFORMANCE_PLACEMENT = "conformance-placement", Architecture, Error, File,
        "A file is used only from one other directory, and placement is enforced.";
    CONFORMANCE_CYCLE = "conformance-cycle", Architecture, Error, Repo,
        "Packages, or Python/TypeScript modules or C/C++ files, depend on each other in a cycle.";
    CONFORMANCE_SIZE = "conformance-size", Architecture, Error, File,
        "A directory holds more files than `max_files_per_dir` allows.";
    TREE_INVARIANT = "tree-invariant", Architecture, Error, Repo,
        "The declared capability tree is inconsistent.";
    BLUEPRINT_LOCK = "blueprint-lock", Blueprint, Error, Repo,
        "A blueprint is invalid, unlocked where a lock is required, or differs from its lock.";
    BLUEPRINT_EVOLUTION = "blueprint-evolution", Blueprint, Error, Repo,
        "A superseding blueprint drops a permanent port of the shape it replaces.";
    BLUEPRINT_CONTRACT = "blueprint-contract", Blueprint, Error, Repo,
        "A locked blueprint's witness fails or its bindings point at missing code.";
    LEANNESS_RATCHET = "leanness-ratchet", Leanness, Error, Repo,
        "A leanness measurement regressed past the committed baseline.";
    DUPLICATE = "duplicate", Leanness, Warning, File,
        "Byte-identical files within one repository (redundant copies).";
    NEAR_DUPLICATE = "near-duplicate", Leanness, Info, File,
        "Highly similar (but not identical) files — likely divergent copies.";
    CLONE_FUNCTION = "clone-function", Leanness, Warning, File,
        "A function body copy-pasted across files (Type-1/2 clone).";
    EMPTY_DIR = "empty-dir", Leanness, Info, File,
        "A directory with no tracked files (dead structure).";
    DEAD_CODE = "dead-code", Leanness, Warning, File,
        "An item that nothing reachable uses.";
    MISPLACED = "misplaced", Leanness, Warning, File,
        "A file used exclusively from one other directory — belongs there.";
    STRUCTURE_CYCLE = "structure-cycle", Leanness, Warning, File,
        "A dependency cycle in the real code graph (mutually-entangled modules).";
    FORGOTTEN_UNDOC = "forgotten-undoc", Health, Info, File,
        "A public item has no documentation.";
    FORGOTTEN_UNWIRED = "forgotten-unwired", Health, Warning, File,
        "A source file that no build target reaches.";
    COVERAGE_UNMEASURED = "coverage-unmeasured", Coverage, Info, Repo,
        "A signal could not be measured for part of the repository.";
}

/// The rule with `id`, if registered.
pub fn lookup(id: &str) -> Option<&'static RuleMeta> {
    REGISTRY.iter().copied().find(|r| r.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn ids_are_unique_and_well_formed() {
        let mut seen = BTreeSet::new();
        for rule in REGISTRY {
            assert!(RuleMeta::is_valid_id(rule.id), "{}", rule.id);
            assert!(seen.insert(rule.id), "duplicate id {}", rule.id);
            assert!(rule.summary.ends_with('.'), "{}", rule.id);
        }
    }

    /// OpenWarrant's `ARCHITECTURE_RULES` (`openwarrant-cli/src/bonsai.rs`).
    #[test]
    fn every_openwarrant_rule_is_registered() {
        for id in [
            "contract-anchor",
            "contract-forbid",
            "contract-seal",
            "conformance-layering",
            "conformance-cycle",
            "conformance-placement",
            "blueprint-contract",
        ] {
            assert!(lookup(id).is_some(), "{id}");
        }
    }
}

//! Rule metadata. Each rule declares one `static` [`RuleMeta`]; the rule crate collects them
//! into its registry, and SARIF output lists the registry so every emitted id is described.

use crate::finding::Severity;

/// What a rule judges. Used to group rules in documentation and output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    /// Declared architecture: contracts, layering, placement, cycles.
    Architecture,
    /// Locked blueprint shapes and their witnesses.
    Blueprint,
    /// Leanness signals and the ratchet: duplicates, clones, dead code, empty structure.
    Leanness,
    /// Code health that is reported but never gates by default: docs, wiring.
    Health,
    /// Disclosure that a signal could not be measured.
    Coverage,
}

/// What a finding of the rule is about, which decides how diff scoping treats it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// One file. Under `--since`/`--staged`, kept only when that file changed.
    File,
    /// The repository as a whole (a removed seal, a ratchet, a lock). Always kept: a change
    /// anywhere can cause it, and its location need not be a changed file.
    Repo,
}

/// The stable description of one rule. `id` is part of Bonsai's semver contract.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct RuleMeta {
    /// Stable kebab-case id, emitted as `rule` in JSON and `ruleId` in SARIF.
    pub id: &'static str,
    /// One sentence, emitted as the SARIF `shortDescription`.
    pub summary: &'static str,
    pub category: Category,
    /// The severity a finding gets unless the rule overrides it for one case.
    pub default_severity: Severity,
    pub scope: Scope,
}

impl RuleMeta {
    /// True when `id` is a well-formed rule id: lowercase ASCII words joined by single `-`.
    pub fn is_valid_id(id: &str) -> bool {
        !id.is_empty()
            && id
                .split('-')
                .all(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_syntax() {
        assert!(RuleMeta::is_valid_id("contract-seal"));
        assert!(RuleMeta::is_valid_id("duplicate"));
        assert!(!RuleMeta::is_valid_id(""));
        assert!(!RuleMeta::is_valid_id("Contract-seal"));
        assert!(!RuleMeta::is_valid_id("contract--seal"));
        assert!(!RuleMeta::is_valid_id("contract-"));
        assert!(!RuleMeta::is_valid_id("contract_seal"));
    }
}

//! Exemptions: `[rules] allow` entries and inline `bonsai:allow` comments.

use bonsai_arch_core::Finding;
use std::collections::BTreeMap;
use std::path::Path;

/// An `allow` entry is `rule` or `rule:path-glob`. A rule name also matches its family
/// (`contract` matches `contract-seal`); `*` matches every rule.
pub(crate) fn matches_allow(f: &Finding, entry: &str) -> bool {
    let (rule, path) = match entry.split_once(':') {
        Some((r, p)) => (r, Some(p)),
        None => (entry, None),
    };
    let id = f.rule.id;
    let rule_ok = rule == "*" || id == rule || id.starts_with(&format!("{rule}-"));
    rule_ok && path.is_none_or(|glob| glob_match(glob, &f.location.file))
}

/// `*` and `**` match anything; `dir/**` matches `dir` and everything under it; `pre*` is a
/// prefix and `*suf` a suffix; anything else must match exactly.
fn glob_match(glob: &str, path: &str) -> bool {
    if glob == "*" || glob == "**" {
        return true;
    }
    if let Some(dir) = glob.strip_suffix("/**") {
        return path == dir || path.starts_with(&format!("{dir}/"));
    }
    if let Some(prefix) = glob.strip_suffix('*') {
        return path.starts_with(prefix);
    }
    if let Some(suffix) = glob.strip_prefix('*') {
        return path.ends_with(suffix);
    }
    glob == path
}

/// Drops findings whose line, or the line above, carries `bonsai:allow` (every rule) or
/// `bonsai:allow(rule, …)`. Returns the kept findings and how many were dropped.
pub(crate) fn inline(root: &Path, findings: Vec<Finding>) -> (Vec<Finding>, usize) {
    let mut cache: BTreeMap<String, Option<Vec<String>>> = BTreeMap::new();
    let mut kept = Vec::new();
    let mut suppressed = 0;
    for f in findings {
        let Some(line) = f.location.line else {
            kept.push(f);
            continue;
        };
        let lines = cache.entry(f.location.file.clone()).or_insert_with(|| {
            std::fs::read_to_string(root.join(&f.location.file))
                .ok()
                .map(|t| t.lines().map(String::from).collect())
        });
        let hit = lines
            .as_deref()
            .is_some_and(|ls| suppresses(ls, line as usize, f.rule.id));
        if hit {
            suppressed += 1;
        } else {
            kept.push(f);
        }
    }
    (kept, suppressed)
}

fn suppresses(lines: &[String], line: usize, rule: &str) -> bool {
    [line, line.saturating_sub(1)]
        .into_iter()
        .filter(|&n| n > 0)
        .filter_map(|n| lines.get(n - 1))
        .filter_map(|text| allow_spec(text))
        .any(|spec| {
            let spec = spec.trim();
            spec.is_empty()
                || spec
                    .split(',')
                    .map(str::trim)
                    .any(|r| r == rule || rule.starts_with(&format!("{r}-")))
        })
}

/// `Some("")` for a bare `bonsai:allow`, `Some("a, b")` for `bonsai:allow(a, b)`.
fn allow_spec(line: &str) -> Option<&str> {
    let after = &line[line.find("bonsai:allow")? + "bonsai:allow".len()..];
    match after.strip_prefix('(') {
        Some(rest) => rest.split_once(')').map(|(inside, _)| inside),
        None => Some(""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bonsai_arch_core::Location;
    use bonsai_arch_rules::registry::{CONTRACT_FORBID, CONTRACT_SEAL};

    #[test]
    fn allow_entries() {
        let f = Finding::new(&CONTRACT_FORBID, "m", Location::at("legacy/a.rs", 3));
        assert!(matches_allow(&f, "contract-forbid"));
        assert!(matches_allow(&f, "contract"));
        assert!(matches_allow(&f, "*"));
        assert!(matches_allow(&f, "contract-forbid:legacy/**"));
        assert!(!matches_allow(&f, "contract-forbid:legacyx/**"));
        assert!(!matches_allow(&f, "contract-seal"));
        assert!(!matches_allow(&f, "contr"));
        let g = Finding::new(&CONTRACT_SEAL, "m", Location::file("legacyx/b.rs"));
        assert!(!matches_allow(&g, "contract-seal:legacy/**"));
    }

    #[test]
    fn inline_comments() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.rs"),
            "// bonsai:allow(contract-forbid) reviewed\nunsafe {}\nunsafe {} // bonsai:allow(dead-code)\n",
        )
        .unwrap();
        let at = |line| Finding::new(&CONTRACT_FORBID, "m", Location::at("a.rs", line));
        let (kept, n) = inline(dir.path(), vec![at(2), at(3)]);
        assert_eq!(n, 1);
        assert_eq!(kept[0].location.line, Some(3));
    }
}

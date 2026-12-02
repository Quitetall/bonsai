//! Path globs for `[health] allow_duplicates`.

/// Whether `path` (repository-relative, `/`-separated) matches `glob`. `*` matches within one
/// path segment, `?` one character of a segment, and a `**` segment any number of segments
/// (including none), so `**/LICENSE` matches `LICENSE` and `crates/a/LICENSE`.
pub fn glob_match(glob: &str, path: &str) -> bool {
    let g: Vec<&str> = glob.split('/').collect();
    let p: Vec<&str> = path.split('/').collect();
    segments(&g, &p)
}

fn segments(glob: &[&str], path: &[&str]) -> bool {
    match glob.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| segments(rest, &path[skip..])),
        Some((seg, rest)) => path
            .split_first()
            .is_some_and(|(first, tail)| segment(seg, first) && segments(rest, tail)),
    }
}

/// One segment against `*` and `?` wildcards.
fn segment(glob: &str, text: &str) -> bool {
    fn go(g: &[char], t: &[char]) -> bool {
        match g.split_first() {
            None => t.is_empty(),
            Some(('*', rest)) => (0..=t.len()).any(|skip| go(rest, &t[skip..])),
            Some(('?', rest)) => !t.is_empty() && go(rest, &t[1..]),
            Some((c, rest)) => t.first() == Some(c) && go(rest, &t[1..]),
        }
    }
    let g: Vec<char> = glob.chars().collect();
    let t: Vec<char> = text.chars().collect();
    go(&g, &t)
}

#[cfg(test)]
mod tests {
    use super::glob_match;

    #[test]
    fn double_star_spans_directories() {
        assert!(glob_match("**/LICENSE", "LICENSE"));
        assert!(glob_match("**/LICENSE", "crates/a/LICENSE"));
        assert!(!glob_match("**/LICENSE", "crates/a/LICENSE.md"));
        assert!(glob_match(
            "**/benchmark.json",
            "t/criterion/x/new/benchmark.json"
        ));
    }

    #[test]
    fn single_star_stays_in_a_segment() {
        assert!(glob_match("docs/*.md", "docs/a.md"));
        assert!(!glob_match("docs/*.md", "docs/sub/a.md"));
        assert!(glob_match("a?c", "abc"));
        assert!(glob_match("vendor/**", "vendor/x/y"));
        assert!(!glob_match("vendor/**", "src/vendor"));
    }
}

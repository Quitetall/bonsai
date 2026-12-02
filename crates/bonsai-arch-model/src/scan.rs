//! The content scan: one pass that reads every file of a list and records what the
//! leanness measurement needs (a strong content hash, a line count and the sub-repository
//! the file belongs to).

use std::path::Path;

/// Files larger than this are counted but not read or hashed: a tracked multi-megabyte
/// blob is not a duplication candidate and reading it stalls the scan.
pub const MAX_FILE_BYTES: u64 = 2_000_000;

/// What the scan learned about one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    /// Repository-relative path.
    pub rel: String,
    /// The deepest nested repository containing the file (empty: the top repository).
    pub sub_repo: String,
    /// Size in bytes (0 for a symbolic link, which is never followed).
    pub size: u64,
    /// blake3 of the contents. `None` for an empty file (identical to every other empty
    /// file, so never a duplicate), one over [`MAX_FILE_BYTES`], an unreadable one and a link.
    pub hash: Option<[u8; 32]>,
    /// Number of lines, counting a final unterminated one (0 when there is no hash).
    pub lines: u32,
}

/// The scan of a whole file list.
#[derive(Debug, Clone, Default)]
pub struct Scan {
    /// One entry per input file, in input order.
    pub files: Vec<FileFacts>,
    /// Directories that are repositories of their own (they hold `.git`), sorted.
    pub sub_repos: Vec<String>,
}

impl Scan {
    /// Reads `files` (repository-relative, `/`-separated) under `root`. A file that cannot
    /// be read is kept without a hash rather than failing the scan.
    pub fn run(root: &Path, files: &[String]) -> Scan {
        let sub_repos = sub_repo_roots(root, files);
        let facts = parallel_map(files, |rel| read_facts(root, rel, &sub_repos));
        Scan {
            files: facts,
            sub_repos,
        }
    }
}

/// Directories, among those that hold a file of the list, that are a git repository: a
/// nested repository has a `.git` directory, a submodule a `.git` file.
fn sub_repo_roots(root: &Path, files: &[String]) -> Vec<String> {
    let mut dirs = std::collections::BTreeSet::new();
    for file in files {
        let mut cur = file.as_str();
        while let Some((head, _)) = cur.rsplit_once('/') {
            if !dirs.insert(head) {
                break;
            }
            cur = head;
        }
    }
    dirs.into_iter()
        .filter(|d| root.join(d).join(".git").exists())
        .map(str::to_string)
        .collect()
}

/// The deepest of `roots` that contains `rel` (empty: the top repository).
fn sub_repo_of<'a>(rel: &str, roots: &'a [String]) -> &'a str {
    roots
        .iter()
        .filter(|r| {
            rel.strip_prefix(r.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|r| r.matches('/').count())
        .map_or("", String::as_str)
}

fn read_facts(root: &Path, rel: &str, sub_repos: &[String]) -> FileFacts {
    let mut facts = FileFacts {
        rel: rel.to_string(),
        sub_repo: sub_repo_of(rel, sub_repos).to_string(),
        size: 0,
        hash: None,
        lines: 0,
    };
    let abs = root.join(rel);
    // A link carries no content of its own; following it would make it a duplicate of its
    // target and risk a cycle.
    let Ok(meta) = std::fs::symlink_metadata(&abs) else {
        return facts;
    };
    if meta.file_type().is_symlink() {
        return facts;
    }
    facts.size = meta.len();
    if facts.size == 0 || facts.size > MAX_FILE_BYTES {
        return facts;
    }
    let Ok(bytes) = std::fs::read(&abs) else {
        return facts;
    };
    let Some(&last) = bytes.last() else {
        return facts;
    };
    facts.hash = Some(*blake3::hash(&bytes).as_bytes());
    let newlines = bytes.iter().filter(|b| **b == b'\n').count() as u32;
    facts.lines = newlines + u32::from(last != b'\n');
    facts
}

/// `f` over `items` on every available core, results in input order.
pub(crate) fn parallel_map<T: Send>(items: &[String], f: impl Fn(&String) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = items.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let f = &f;
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| scope.spawn(move || part.iter().map(f).collect::<Vec<T>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("scan worker panicked"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn hashes_lines_binaries_and_empties() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("a.rs"), "fn main() {}\nlet x = 1;\n").unwrap();
        fs::write(root.join("b.rs"), "fn main() {}\nlet x = 1;\n").unwrap();
        fs::write(root.join("c.rs"), "fn other() {}").unwrap();
        fs::write(root.join("bin"), [0u8, 1, 2, 0, 9]).unwrap();
        fs::write(root.join("empty"), "").unwrap();
        let names: Vec<String> = ["a.rs", "b.rs", "bin", "c.rs", "empty", "gone"]
            .map(String::from)
            .to_vec();
        let scan = Scan::run(root, &names);
        let by = |n: &str| scan.files.iter().find(|f| f.rel == n).unwrap();
        assert_eq!(by("a.rs").hash, by("b.rs").hash);
        assert_ne!(by("a.rs").hash, by("c.rs").hash);
        assert_eq!(by("a.rs").lines, 2);
        assert_eq!(by("c.rs").lines, 1, "a final unterminated line counts");
        assert!(by("bin").hash.is_some());
        assert!(by("empty").hash.is_none());
        assert!(by("gone").hash.is_none());
        let order: Vec<_> = scan.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(order, ["a.rs", "b.rs", "bin", "c.rs", "empty", "gone"]);
    }

    #[test]
    fn the_deepest_nested_repository_owns_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for p in ["sub/.git", "sub/inner/.git"] {
            fs::create_dir_all(root.join(p)).unwrap();
        }
        fs::write(root.join("sub/x"), "x\n").unwrap();
        fs::write(root.join("sub/inner/y"), "y\n").unwrap();
        fs::write(root.join("top"), "t\n").unwrap();
        let names: Vec<String> = ["sub/inner/y", "sub/x", "top"].map(String::from).to_vec();
        let scan = Scan::run(root, &names);
        assert_eq!(scan.sub_repos, ["sub", "sub/inner"]);
        let subs: Vec<_> = scan.files.iter().map(|f| f.sub_repo.as_str()).collect();
        assert_eq!(subs, ["sub/inner", "sub", ""]);
    }

    #[test]
    fn a_symlink_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("real"), "content\n").unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let names: Vec<String> = ["link", "real"].map(String::from).to_vec();
        let scan = Scan::run(root, &names);
        assert!(scan.files[0].hash.is_none());
        assert!(scan.files[1].hash.is_some());
    }
}

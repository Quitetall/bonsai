//! `#include` resolution.
//!
//! For `#include "x"` the search order is: the including file's own directory, `-iquote`
//! directories, `-I` directories, `-isystem` directories. For `#include <x>`: `-I`, then
//! `-isystem`. The directories come from the file's `compile_commands.json` entry, else from
//! the include directories of the CMake units above it, nearest first.
//!
//! When that finds nothing, two documented fallbacks apply, both flagged `heuristic` on the
//! edge (the real build reaches the file through something not evaluated: a library's
//! exported include directory, a CMake variable, a generated include path):
//! 1. the `PUBLIC`/`INTERFACE` include directories every CMake target declares, searched together;
//!    a single hit wins (this is how `target_link_libraries(app PRIVATE common)` giving `app`
//!    `common/`'s include directory is approximated);
//! 2. if exactly one repository file's path ends in `/x` (or equals `x`), it is the target.
//!
//! Zero or several candidates leave the include unresolved.
//!
//! An unresolved include is [`UnresolvedKind::External`] when it is evidently outside the
//! repository (an extension-less standard header, a C or POSIX system header, an absolute
//! path, a computed include, a `dir/x.h` whose `dir/` holds no header in the repository) and
//! [`UnresolvedKind::Missing`] when it should have been here. A quoted include is missing when
//! it has no directory part or its directory part (`gen/` in `"gen/x.h"`) holds headers in the
//! repository. An angle include is missing only when, besides that, a file of that name
//! exists somewhere in the repository (ambiguous or in the wrong place): an angle include
//! naming nothing we have is taken for a third-party header. Generated headers (`config.h` written by the build) therefore show up as
//! missing; that is the honest answer for a static tool.

use super::units::{join, Flags};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// How an include was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IncludeForm {
    /// `#include "x"`.
    Quote,
    /// `#include <x>`.
    Angle,
    /// `#include MACRO`: not statically resolvable.
    Computed,
}

/// One `#include` directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncludeStmt {
    /// 1-based line.
    pub line: u32,
    /// The path as written, without the quotes or angle brackets.
    pub spec: String,
    /// How it was written.
    pub form: IncludeForm,
}

/// An include that resolved to a repository file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncludeEdge {
    /// The including file.
    pub from: String,
    /// The file it names.
    pub to: String,
    /// 1-based line.
    pub line: u32,
    /// The path as written.
    pub spec: String,
    /// How it was written.
    pub form: IncludeForm,
    /// Found by the unique-suffix fallback, not by a search path.
    pub heuristic: bool,
}

/// Why an include did not resolve to a repository file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UnresolvedKind {
    /// It should be in the repository and is not (or is ambiguous): a generated header, a
    /// missing file, or a resolution gap.
    Missing,
    /// A system or third-party header.
    External,
}

/// An include that did not resolve to a repository file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedInclude {
    /// The including file.
    pub file: String,
    /// 1-based line.
    pub line: u32,
    /// The path as written.
    pub spec: String,
    /// Why.
    pub kind: UnresolvedKind,
    /// How it was written.
    pub form: IncludeForm,
}

/// The result of resolving every include of a repository.
#[derive(Debug, Clone, Default)]
pub struct IncludeGraph {
    /// Every resolved include, in file then source order.
    pub edges: Vec<IncludeEdge>,
    /// File to the files it includes, self-includes left out.
    pub graph: BTreeMap<String, BTreeSet<String>>,
    /// Includes that reached no repository file.
    pub unresolved: Vec<UnresolvedInclude>,
}

/// C and POSIX headers that live in the system, never in the repository.
const SYSTEM_HEADERS: &[&str] = &[
    "assert.h",
    "complex.h",
    "ctype.h",
    "errno.h",
    "fenv.h",
    "float.h",
    "inttypes.h",
    "iso646.h",
    "limits.h",
    "locale.h",
    "math.h",
    "setjmp.h",
    "signal.h",
    "stdalign.h",
    "stdarg.h",
    "stdatomic.h",
    "stdbool.h",
    "stddef.h",
    "stdint.h",
    "stdio.h",
    "stdlib.h",
    "stdnoreturn.h",
    "string.h",
    "tgmath.h",
    "threads.h",
    "time.h",
    "uchar.h",
    "wchar.h",
    "wctype.h",
    "unistd.h",
    "fcntl.h",
    "dirent.h",
    "dlfcn.h",
    "pthread.h",
    "sched.h",
    "semaphore.h",
    "poll.h",
    "netdb.h",
    "regex.h",
    "getopt.h",
    "termios.h",
    "pwd.h",
    "grp.h",
    "libgen.h",
    "fnmatch.h",
    "glob.h",
    "strings.h",
    "syslog.h",
    "utime.h",
    "wordexp.h",
    "windows.h",
    "winsock2.h",
    "ws2tcpip.h",
    "io.h",
    "direct.h",
    "process.h",
    "malloc.h",
    "alloca.h",
    "endian.h",
    "immintrin.h",
    "emmintrin.h",
    "xmmintrin.h",
    "smmintrin.h",
    "arm_neon.h",
    "arm_acle.h",
    "cpuid.h",
    "intrin.h",
    "x86intrin.h",
];

/// Directory prefixes of system headers.
const SYSTEM_PREFIXES: &[&str] = &[
    "sys",
    "linux",
    "asm",
    "net",
    "netinet",
    "arpa",
    "bits",
    "mach",
    "os",
    "objc",
    "boost",
    "CoreFoundation",
    "Foundation",
    "Metal",
    "MetalKit",
    "Accelerate",
    "windows",
];

/// Repository facts resolution needs.
pub struct Resolver {
    files: HashSet<String>,
    /// File name to every path with that name.
    by_name: HashMap<String, Vec<String>>,
    /// Every trailing directory path (`a/b/c` gives `c`, `b/c`, `a/b/c`) of a header file.
    header_dirs: HashSet<String>,
    /// File names of every header.
    header_names: HashSet<String>,
    /// Exported include directories declared by any CMake target, deduplicated.
    global_dirs: Vec<String>,
}

/// The outcome for one include.
pub enum Outcome {
    /// Resolved to `to`; `heuristic` when found by the suffix fallback.
    Hit {
        /// The repository file.
        to: String,
        /// Found by the fallback.
        heuristic: bool,
    },
    /// Not in the repository.
    Miss(UnresolvedKind),
}

impl Resolver {
    /// Indexes the repository's `files`; `global_dirs` are the include directories declared by
    /// CMake files anywhere.
    pub fn new(files: &[String], global_dirs: Vec<String>) -> Self {
        let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
        let mut header_dirs = HashSet::new();
        let mut header_names = HashSet::new();
        for f in files {
            let (dir, name) = f.rsplit_once('/').unwrap_or(("", f));
            by_name.entry(name.to_string()).or_default().push(f.clone());
            if is_header(name) {
                header_names.insert(name.to_string());
                let mut rest = dir;
                while !rest.is_empty() {
                    header_dirs.insert(rest.to_string());
                    rest = rest.split_once('/').map_or("", |(_, r)| r);
                }
            }
        }
        Resolver {
            files: files.iter().cloned().collect(),
            by_name,
            header_dirs,
            header_names,
            global_dirs,
        }
    }

    fn probe(&self, dir: &str, spec: &str) -> Option<String> {
        join(dir, spec).filter(|p| self.files.contains(p))
    }

    /// Resolves `stmt` written in `file`, compiled with `flags`.
    pub fn resolve(&self, file: &str, stmt: &IncludeStmt, flags: &Flags) -> Outcome {
        let spec = stmt.spec.as_str();
        if stmt.form == IncludeForm::Computed || spec.starts_with('/') || spec.is_empty() {
            return Outcome::Miss(UnresolvedKind::External);
        }
        let own = file.rsplit_once('/').map_or("", |(d, _)| d);
        let quote_dirs: &[&[String]] = &[&flags.iquote, &flags.include, &flags.system];
        let angle_dirs: &[&[String]] = &[&flags.include, &flags.system];
        let searched = std::iter::once(own)
            .filter(|_| stmt.form == IncludeForm::Quote)
            .chain(
                if stmt.form == IncludeForm::Quote {
                    quote_dirs
                } else {
                    angle_dirs
                }
                .iter()
                .flat_map(|d| d.iter().map(String::as_str)),
            );
        for dir in searched {
            if let Some(to) = self.probe(dir, spec) {
                return Outcome::Hit {
                    to,
                    heuristic: false,
                };
            }
        }
        let mut pooled: Vec<String> = self
            .global_dirs
            .iter()
            .filter_map(|dir| self.probe(dir, spec))
            .collect();
        pooled.dedup();
        if let [to] = pooled.as_slice() {
            return Outcome::Hit {
                to: to.clone(),
                heuristic: true,
            };
        }
        if let Some(to) = self.suffix_match(spec) {
            return Outcome::Hit {
                to,
                heuristic: true,
            };
        }
        Outcome::Miss(self.classify(stmt))
    }

    /// The single repository file whose path ends in `spec`.
    fn suffix_match(&self, spec: &str) -> Option<String> {
        let spec = spec.trim_start_matches("./");
        let spec = spec.trim_start_matches("../");
        let name = spec.rsplit('/').next()?;
        let tail = format!("/{spec}");
        let mut hits = self
            .by_name
            .get(name)?
            .iter()
            .filter(|p| p.as_str() == spec || p.ends_with(&tail));
        let first = hits.next()?;
        hits.next().is_none().then(|| first.clone())
    }

    fn classify(&self, stmt: &IncludeStmt) -> UnresolvedKind {
        let spec = stmt.spec.as_str();
        let name = spec.rsplit('/').next().unwrap_or(spec);
        let first = spec.split('/').next().unwrap_or(spec);
        let system = SYSTEM_HEADERS.contains(&name) && !spec.contains('/')
            || SYSTEM_PREFIXES.contains(&first) && spec.contains('/');
        if system || !name.contains('.') {
            return UnresolvedKind::External;
        }
        let local = spec.trim_start_matches("./");
        let local = local.trim_start_matches("../");
        let dir_part = local.rsplit_once('/').map_or("", |(d, _)| d);
        let named_here = self.header_names.contains(name);
        let here = match stmt.form {
            // A quoted include should be ours: bare, or in a directory of headers we have.
            IncludeForm::Quote => dir_part.is_empty() || self.header_dirs.contains(dir_part),
            // An angle include is ours only when a file of that name exists but did not match.
            _ => named_here && (dir_part.is_empty() || self.header_dirs.contains(dir_part)),
        };
        if here {
            UnresolvedKind::Missing
        } else {
            UnresolvedKind::External
        }
    }
}

fn is_header(name: &str) -> bool {
    matches!(
        name.rsplit_once('.').map(|(_, e)| e),
        Some("h" | "hpp" | "hh" | "hxx" | "ipp" | "inl")
    )
}

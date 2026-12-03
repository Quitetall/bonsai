//! The refusals and failures of a refactor, as typed values.

use bonsai_arch_lang::FileRole;
use std::fmt;

/// A module reference in a script: where it is and how it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptRef {
    /// The file holding it.
    pub file: String,
    /// Its 1-based line.
    pub line: u32,
    /// The specifier as written.
    pub spec: String,
}

impl ScriptRef {
    pub(crate) fn boxed(file: impl Into<String>, line: u32, spec: impl Into<String>) -> Box<Self> {
        Box::new(ScriptRef {
            file: file.into(),
            line,
            spec: spec.into(),
        })
    }
}

/// A precondition that does not hold. Nothing has been touched when one is returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Precondition {
    /// The directory is not inside a git repository (or git cannot run).
    NotAGitRepo(String),
    /// `git status --porcelain` is not empty; the text is its output.
    DirtyTree(String),
    /// A path is absolute, climbs out of the repository, or is empty.
    BadPath(String),
    /// The source file is not part of the repository.
    SourceMissing(String),
    /// Not a Rust, Python, TypeScript or JavaScript source file.
    UnsupportedLanguage(String),
    /// The destination's extension differs from the source's (`.ts` to `.js`, `.js` to `.mjs`).
    ExtensionChange {
        /// The source path.
        from: String,
        /// The destination path.
        to: String,
    },
    /// The destination's basename is `index.*`; importers would name its directory.
    DestinationIndex(String),
    /// A `package.json` names the file as an entry point (`main`, `exports`, …), which Bonsai
    /// does not edit.
    EntryPoint {
        /// The manifest.
        manifest: String,
        /// The file.
        file: String,
    },
    /// A reference to the moved file that Bonsai cannot respell for the new location.
    UnrewritableReference {
        /// Where, and as what.
        at: Box<ScriptRef>,
        /// Why it cannot be respelled.
        why: String,
    },
    /// After the move, a reference that does not name the moved file would resolve to a
    /// different file (the destination shadows or captures it).
    ResolutionChange {
        /// Where, and as what.
        at: Box<ScriptRef>,
        /// What it names now.
        before: String,
        /// What it would name after the move.
        after: String,
    },
    /// No verifier exists for the default check; a move is never applied unverified.
    NoVerifier(String),
    /// The destination already exists (a file, or a module of that name).
    DestinationExists(String),
    /// The destination's basename is `mod.rs`; the module name would come from its directory.
    DestinationModRs(String),
    /// The destination's file name is not a valid module name.
    BadModuleName(String),
    /// The source file is not in any package.
    NoPackage(String),
    /// Source and destination belong to different packages.
    CrossPackage {
        /// Package of the source.
        from: String,
        /// Package of the destination.
        to: String,
    },
    /// The move would change the file's role (source into tests, benches or examples, or a
    /// file that is not source to begin with).
    RoleChange {
        /// What the source file is.
        from: FileRole,
        /// Why the destination does not fit.
        why: String,
    },
    /// The destination is outside the package's source roots.
    OutsideSourceRoots(String),
    /// The destination's parent module does not exist yet; Bonsai never creates one.
    ParentModuleMissing(String),
    /// The module is reachable as public API; moving it changes downstream paths.
    PublicApi(String),
    /// The module's declaration is `pub(super)` or `pub(in …)`; its meaning depends on the parent.
    RestrictedVisibility(String),
    /// The module shape is not supported (crate root, children, `#[path]`, shared by targets…).
    UnsupportedModule(String),
    /// Source and destination are the same.
    NoOp,
}

impl fmt::Display for Precondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Precondition::NotAGitRepo(why) => write!(f, "not a git repository: {why}"),
            Precondition::DirtyTree(status) => write!(
                f,
                "the git working tree is not clean; commit or stash first:\n{}",
                status.trim_end()
            ),
            Precondition::BadPath(p) => write!(f, "`{p}` is not a path inside the repository"),
            Precondition::SourceMissing(p) => write!(f, "source `{p}` is not a file of the repository"),
            Precondition::UnsupportedLanguage(p) => write!(
                f,
                "`{p}` is not a Rust, Python, TypeScript or JavaScript source file"
            ),
            Precondition::ExtensionChange { from, to } => write!(
                f,
                "`{from}` and `{to}` have different extensions; a move keeps the file's extension"
            ),
            Precondition::DestinationIndex(p) => write!(
                f,
                "destination `{p}` is an `index` file; importers would name its directory, so name the file explicitly"
            ),
            Precondition::EntryPoint { manifest, file } => write!(
                f,
                "`{manifest}` names `{file}` as an entry point; Bonsai does not edit package manifests"
            ),
            Precondition::UnrewritableReference { at, why } => write!(
                f,
                "`{}:{}` reaches the file as `{}`, which Bonsai cannot respell: {why}",
                at.file, at.line, at.spec
            ),
            Precondition::ResolutionChange { at, before, after } => write!(
                f,
                "`{}:{}` imports `{}`, which names {before} now but would name {after} after the move",
                at.file, at.line, at.spec
            ),
            Precondition::NoVerifier(why) => write!(
                f,
                "no verifier for this move ({why}); install one or set `[refactor] verify`"
            ),
            Precondition::DestinationExists(p) => write!(
                f,
                "destination `{p}` already exists; a move never overwrites"
            ),
            Precondition::DestinationModRs(p) => write!(
                f,
                "destination `{p}` is a `mod.rs`; name the module file explicitly"
            ),
            Precondition::BadModuleName(p) => write!(f, "`{p}` is not a valid module file name"),
            Precondition::NoPackage(p) => write!(f, "`{p}` belongs to no package"),
            Precondition::CrossPackage { from, to } => write!(
                f,
                "source is in package `{from}` but the destination is in `{to}`; moves stay inside one package"
            ),
            Precondition::RoleChange { from, why } => {
                write!(f, "the move would change the file's role ({from:?}): {why}")
            }
            Precondition::OutsideSourceRoots(p) => {
                write!(f, "destination `{p}` is outside the package's source roots")
            }
            Precondition::ParentModuleMissing(dir) => write!(
                f,
                "no module owns directory `{dir}`; declare the parent module first (Bonsai never creates one)"
            ),
            Precondition::PublicApi(path) => write!(
                f,
                "`{path}` is public API of its crate; moving it changes downstream paths (pass --allow-api-change)"
            ),
            Precondition::RestrictedVisibility(v) => write!(
                f,
                "the module is declared `{v}`, which depends on its parent; Bonsai changes no visibility"
            ),
            Precondition::UnsupportedModule(why) => write!(f, "unsupported module: {why}"),
            Precondition::NoOp => write!(f, "source and destination are the same"),
        }
    }
}

/// Why a refactor did not happen.
#[derive(Debug)]
pub enum RefactorError {
    /// A precondition failed; the tree is untouched. Exit code 1.
    Precondition(Precondition),
    /// An edit was rejected before anything was written; the tree is untouched. Exit code 1.
    Edit(String),
    /// The change was applied, the verify command failed, and the tree was restored and
    /// proven identical. Exit code 1.
    VerifyFailed {
        /// The command that ran.
        command: String,
        /// The tail of its output.
        output: String,
    },
    /// The run was interrupted by a signal; the tree was restored. Exit code 1.
    Interrupted,
    /// The tree could not be restored to its original state. Exit code 2.
    RollbackIncomplete(String),
    /// An I/O failure outside the above (the tree was restored when it had been touched).
    Io(String),
}

impl RefactorError {
    /// The process exit code this error maps to.
    pub fn exit_code(&self) -> u8 {
        match self {
            RefactorError::Precondition(_)
            | RefactorError::Edit(_)
            | RefactorError::VerifyFailed { .. }
            | RefactorError::Interrupted => 1,
            RefactorError::RollbackIncomplete(_) | RefactorError::Io(_) => 2,
        }
    }
}

impl fmt::Display for RefactorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RefactorError::Precondition(p) => write!(f, "refused: {p}"),
            RefactorError::Edit(why) => write!(f, "refused: edit rejected: {why}"),
            RefactorError::VerifyFailed { command, output } => write!(
                f,
                "verify failed (`{command}`); every file was restored:\n{}",
                output.trim_end()
            ),
            RefactorError::Interrupted => write!(f, "interrupted; every file was restored"),
            RefactorError::RollbackIncomplete(why) => {
                write!(f, "ROLLBACK INCOMPLETE, inspect the tree by hand: {why}")
            }
            RefactorError::Io(why) => write!(f, "i/o error: {why}"),
        }
    }
}

impl std::error::Error for RefactorError {}

impl From<Precondition> for RefactorError {
    fn from(p: Precondition) -> Self {
        RefactorError::Precondition(p)
    }
}

impl From<std::io::Error> for RefactorError {
    fn from(e: std::io::Error) -> Self {
        RefactorError::Io(e.to_string())
    }
}

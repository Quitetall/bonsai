//! `bonsai index --generate`: one SCIP index per Cargo workspace, Python project and
//! TypeScript project.
//!
//! rust-analyzer indexes one workspace at a time, and a repository often holds several (a
//! crate excluded from the root workspace, a fuzz target, a nested product). Each gets its own
//! `.bonsai/indexes/rust-<dir>.scip`; the loader rebases its paths onto the repository root.
//! Python projects go through scip-python (`python-<dir>.scip`) and TypeScript projects through
//! scip-typescript (`typescript-<dir>.scip`). An indexer that is missing, offline, times out or
//! fails is reported on stderr and skipped: the package stays `coverage-unmeasured`, never
//! faked.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where generated indexes go, relative to the repository root.
const INDEX_DIR: &str = ".bonsai/indexes";

/// The workspace roots (repository-relative, `""` for the root) of every Cargo manifest in
/// `manifests`, as `cargo metadata` reports them. Roots outside the repository are dropped.
pub fn workspace_roots(root: &Path, manifests: &[&str]) -> Vec<String> {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut roots = BTreeSet::new();
    for manifest in manifests {
        let out = Command::new("cargo")
            .args([
                "metadata",
                "--no-deps",
                "--offline",
                "--format-version",
                "1",
            ])
            .arg("--manifest-path")
            .arg(root.join(manifest))
            .stderr(Stdio::null())
            .output();
        let Ok(out) = out else { continue };
        if !out.status.success() {
            continue;
        }
        let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
            continue;
        };
        let Some(ws) = meta["workspace_root"].as_str() else {
            continue;
        };
        if let Ok(rel) = Path::new(ws).strip_prefix(&canonical) {
            roots.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    roots.into_iter().collect()
}

/// Pinned scip-python release, run through `npx` when no `scip-python` is on `PATH`.
pub const SCIP_PYTHON_VERSION: &str = "0.6.8";
/// Pinned scip-typescript release, run through `npx` when no `scip-typescript` is on `PATH`.
pub const SCIP_TYPESCRIPT_VERSION: &str = "0.6.2";
/// How long one indexer may run before it is killed and reported.
const INDEXER_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// A language `--generate` can index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub enum Lang {
    /// Cargo workspaces, through rust-analyzer.
    Rust,
    /// Python projects, through scip-python.
    Python,
    /// TypeScript/JavaScript packages with a tsconfig, through scip-typescript.
    Typescript,
}

impl Lang {
    /// The prefix of this language's index files.
    pub fn prefix(self) -> &'static str {
        match self {
            Lang::Rust => "rust",
            Lang::Python => "python",
            Lang::Typescript => "typescript",
        }
    }
}

/// One indexer invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The language it indexes.
    pub lang: Lang,
    /// The directory shown in messages (repository-relative, `.` for the root).
    pub shown: String,
    /// The working directory of the process.
    pub dir: PathBuf,
    /// The program to run.
    pub program: String,
    /// Its arguments, ending with the output path.
    pub args: Vec<String>,
    /// The final index file; the indexer writes `<target>.partial` and it is renamed on success.
    pub target: PathBuf,
}

/// The slug of the repository-relative directory `rel`.
fn slug(rel: &str) -> String {
    if rel.is_empty() {
        "root".to_string()
    } else {
        rel.replace('/', "-")
    }
}

/// The index file for the directory at `rel`.
fn index_name(lang: Lang, rel: &str) -> String {
    format!("{}-{}.scip", lang.prefix(), slug(rel))
}

fn shown(rel: &str) -> String {
    if rel.is_empty() { "." } else { rel }.to_string()
}

/// True when `bin` is an executable file on `PATH`.
fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// `(program, leading args)` of an npm-distributed indexer: the binary itself when installed,
/// otherwise the pinned release through `npx`.
fn node_tool(bin: &str, package: &str, version: &str, installed: bool) -> (String, Vec<String>) {
    if installed {
        (bin.to_string(), Vec::new())
    } else {
        (
            "npx".to_string(),
            vec!["--yes".to_string(), format!("{package}@{version}")],
        )
    }
}

fn partial_of(target: &Path) -> PathBuf {
    target.with_extension("scip.partial")
}

/// The rust-analyzer job for the workspace at `rel`.
pub fn rust_job(root: &Path, index_dir: &Path, rel: &str) -> Job {
    let target = index_dir.join(index_name(Lang::Rust, rel));
    Job {
        lang: Lang::Rust,
        shown: shown(rel),
        dir: root.to_path_buf(),
        program: "rust-analyzer".into(),
        args: vec![
            "scip".into(),
            root.join(rel).to_string_lossy().into_owned(),
            "--output".into(),
            partial_of(&target).to_string_lossy().into_owned(),
        ],
        target,
    }
}

/// The scip-python job for the project named `name` at `rel`, run from the project root.
pub fn python_job(root: &Path, index_dir: &Path, rel: &str, name: &str, installed: bool) -> Job {
    let target = index_dir.join(index_name(Lang::Python, rel));
    let (program, mut args) = node_tool(
        "scip-python",
        "@sourcegraph/scip-python",
        SCIP_PYTHON_VERSION,
        installed,
    );
    let project = if name.is_empty() {
        slug(rel)
    } else {
        name.to_string()
    };
    args.extend([
        "index".into(),
        "--project-name".into(),
        project,
        "--output".into(),
        partial_of(&target).to_string_lossy().into_owned(),
    ]);
    Job {
        lang: Lang::Python,
        shown: shown(rel),
        dir: root.join(rel),
        program,
        args,
        target,
    }
}

/// The scip-typescript job for the config at repository-relative `config` (`tsconfig.json` or
/// `jsconfig.json`), run in the config's directory. A directory with no `tsconfig.json` gets
/// `--infer-tsconfig`.
pub fn typescript_job(root: &Path, index_dir: &Path, config: &str, installed: bool) -> Job {
    let (rel, file) = config.rsplit_once('/').unwrap_or(("", config));
    let target = index_dir.join(index_name(Lang::Typescript, rel));
    let (program, mut args) = node_tool(
        "scip-typescript",
        "@sourcegraph/scip-typescript",
        SCIP_TYPESCRIPT_VERSION,
        installed,
    );
    args.push("index".into());
    if file != "tsconfig.json" {
        args.push("--infer-tsconfig".into());
    }
    args.extend([
        "--output".into(),
        partial_of(&target).to_string_lossy().into_owned(),
    ]);
    Job {
        lang: Lang::Typescript,
        shown: shown(rel),
        dir: root.join(rel),
        program,
        args,
        target,
    }
}

/// Every job for the `langs` selected, in a stable order: Rust workspaces (`workspaces`), then
/// the model's Python projects, then its TypeScript configs (each directory once).
pub fn plan(
    root: &Path,
    langs: &[Lang],
    workspaces: &[String],
    model: &bonsai_arch_model::RepoModel,
) -> Vec<Job> {
    // Indexers run inside each package directory, so a relative `--root` (the default `.`)
    // would put the output path under the package instead of the repository.
    let root = &std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let dir = root.join(INDEX_DIR);
    let mut jobs = Vec::new();
    if langs.contains(&Lang::Rust) {
        jobs.extend(workspaces.iter().map(|w| rust_job(root, &dir, w)));
    }
    if langs.contains(&Lang::Python) {
        let installed = on_path("scip-python");
        let mut seen = BTreeSet::new();
        for p in &model.python().projects {
            if seen.insert(p.root.clone()) {
                jobs.push(python_job(root, &dir, &p.root, &p.name, installed));
            }
        }
    }
    if langs.contains(&Lang::Typescript) {
        let installed = on_path("scip-typescript");
        let mut seen = BTreeSet::new();
        for config in model
            .typescript()
            .packages
            .iter()
            .filter_map(|p| p.tsconfig.as_ref())
        {
            let parent = config.rsplit_once('/').map_or("", |(d, _)| d);
            if seen.insert(parent.to_string()) {
                jobs.push(typescript_job(root, &dir, config, installed));
            }
        }
    }
    jobs
}

/// Runs `job` to completion or until `timeout`, killing its whole process tree on a timeout.
fn run_job(job: &Job, timeout: Duration) -> Result<(), String> {
    let mut cmd = Command::new(&job.program);
    cmd.args(&job.args)
        .current_dir(&job.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group, so a timeout also kills what npx starts.
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("running {} (is it installed?): {e}", job.program))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(s)) => return Err(format!("{} exited with {s}", job.program)),
            Ok(None) if Instant::now() >= deadline => {
                #[cfg(unix)]
                // SAFETY: signalling the process group we created; no memory is touched.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} timed out after {}s",
                    job.program,
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("waiting for {}: {e}", job.program)),
        }
    }
}

/// Runs `jobs`, `jobs_at_once` at a time, replacing the previous index files of the languages
/// involved. Returns the indexes written; a job whose indexer cannot run is reported on stderr
/// (one line naming the package and the reason) and left out.
pub fn generate(
    root: &Path,
    jobs: &[Job],
    langs: &[Lang],
    jobs_at_once: usize,
) -> std::io::Result<Vec<PathBuf>> {
    generate_with(root, jobs, langs, jobs_at_once, INDEXER_TIMEOUT)
}

fn generate_with(
    root: &Path,
    jobs: &[Job],
    langs: &[Lang],
    jobs_at_once: usize,
    timeout: Duration,
) -> std::io::Result<Vec<PathBuf>> {
    let dir = root.join(INDEX_DIR);
    std::fs::create_dir_all(&dir)?;
    let next = AtomicUsize::new(0);
    let written = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs_at_once.max(1) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(i) else { break };
                let partial = partial_of(&job.target);
                let label = format!("{} {}", job.lang.prefix(), job.shown);
                eprintln!("bonsai index: {} {}", job.program, job.args.join(" "));
                match run_job(job, timeout) {
                    Ok(()) if std::fs::rename(&partial, &job.target).is_ok() => {
                        written
                            .lock()
                            .expect("no worker panics")
                            .push(job.target.clone());
                    }
                    Ok(()) => {
                        eprintln!("bonsai index: {label}: {} wrote no index", job.program);
                    }
                    Err(reason) => {
                        let _ = std::fs::remove_file(&partial);
                        eprintln!("bonsai index: {label}: {reason}");
                    }
                }
            });
        }
    });
    let mut written = written.into_inner().expect("no worker panics");
    written.sort();
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = langs
            .iter()
            .any(|l| name.starts_with(&format!("{}-", l.prefix())));
        // Compare names: `written` holds the jobs' (absolute) targets, `path` is under `root`
        // as given, which may be relative.
        let fresh = written
            .iter()
            .any(|w| w.file_name() == Some(entry.file_name().as_os_str()));
        if ours && name.ends_with(".scip") && !fresh {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_names_are_flat_and_distinct() {
        assert_eq!(index_name(Lang::Rust, ""), "rust-root.scip");
        assert_eq!(
            index_name(Lang::Rust, "crates/blut-dsl"),
            "rust-crates-blut-dsl.scip"
        );
        assert_ne!(
            index_name(Lang::Rust, "a/b"),
            index_name(Lang::Rust, "a-b/c")
        );
        assert_eq!(index_name(Lang::Python, "py/x"), "python-py-x.scip");
        assert_eq!(index_name(Lang::Typescript, ""), "typescript-root.scip");
    }

    #[test]
    fn a_relative_root_still_gives_absolute_output_paths() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("pyproject.toml"),
            "[project]\nname = \"p\"\n",
        )
        .unwrap();
        std::fs::create_dir(tmp.path().join("p")).unwrap();
        std::fs::write(tmp.path().join("p/__init__.py"), "").unwrap();
        let model = bonsai_arch_model::RepoModel::load(tmp.path()).unwrap();
        let _ = model.python();
        let jobs = plan(Path::new("."), &[Lang::Python], &[], &model);
        assert!(!jobs.is_empty());
        for job in &jobs {
            let out = job.args.last().unwrap();
            assert!(Path::new(out).is_absolute(), "{out} is relative");
        }
    }

    #[test]
    fn rust_command_line() {
        let j = rust_job(Path::new("/r"), Path::new("/r/.bonsai/indexes"), "w");
        assert_eq!(j.program, "rust-analyzer");
        assert_eq!(
            j.args,
            [
                "scip",
                "/r/w",
                "--output",
                "/r/.bonsai/indexes/rust-w.scip.partial"
            ]
        );
    }

    #[test]
    fn python_command_line_runs_in_the_project_root() {
        let idx = Path::new("/r/.bonsai/indexes");
        let j = python_job(Path::new("/r"), idx, "py/pkg", "pkg", true);
        assert_eq!(j.program, "scip-python");
        assert_eq!(j.dir, Path::new("/r/py/pkg"));
        assert_eq!(
            j.args,
            [
                "index",
                "--project-name",
                "pkg",
                "--output",
                "/r/.bonsai/indexes/python-py-pkg.scip.partial"
            ]
        );
        let j = python_job(Path::new("/r"), idx, "", "", false);
        assert_eq!(j.program, "npx");
        assert_eq!(
            &j.args[..4],
            [
                "--yes",
                "@sourcegraph/scip-python@0.6.8",
                "index",
                "--project-name"
            ]
        );
        assert_eq!(
            j.args[4], "root",
            "an unnamed project falls back to its slug"
        );
    }

    #[test]
    fn typescript_command_line_infers_only_without_a_tsconfig() {
        let idx = Path::new("/r/.bonsai/indexes");
        let ts = typescript_job(Path::new("/r"), idx, "web/tsconfig.json", true);
        assert_eq!(ts.program, "scip-typescript");
        assert_eq!(ts.dir, Path::new("/r/web"));
        assert_eq!(
            ts.args,
            [
                "index",
                "--output",
                "/r/.bonsai/indexes/typescript-web.scip.partial"
            ]
        );
        let js = typescript_job(Path::new("/r"), idx, "jsconfig.json", false);
        assert_eq!(js.program, "npx");
        assert_eq!(
            js.args[..4],
            [
                "--yes",
                "@sourcegraph/scip-typescript@0.6.2",
                "index",
                "--infer-tsconfig"
            ]
        );
        assert_eq!(js.dir, Path::new("/r"));
        assert!(js.target.ends_with("typescript-root.scip"));
    }

    #[test]
    fn a_missing_indexer_is_reported_not_fatal() {
        let tmp = tempfile::tempdir().unwrap();
        let idx = tmp.path().join(INDEX_DIR);
        let mut job = python_job(tmp.path(), &idx, "", "p", true);
        job.program = "bonsai-no-such-indexer".into();
        let out = generate_with(
            tmp.path(),
            &[job],
            &[Lang::Python],
            2,
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(out.is_empty());
    }

    /// The root as given and the jobs' targets can spell the same directory differently (a
    /// relative `--root`, a symlink); a fresh index must not be taken for a stale one.
    #[cfg(unix)]
    #[test]
    fn a_fresh_index_survives_cleanup_under_another_spelling_of_the_root() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let idx = real.join(INDEX_DIR);
        let mut job = python_job(&real, &idx, "", "p", true);
        let partial = partial_of(&job.target);
        job.program = "sh".into();
        job.args = vec!["-c".into(), format!("touch '{}'", partial.display())];
        let out =
            generate_with(&link, &[job], &[Lang::Python], 1, Duration::from_secs(30)).unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0].exists(), "{} was removed as stale", out[0].display());
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_indexer_is_killed_at_the_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let idx = tmp.path().join(INDEX_DIR);
        let mut job = python_job(tmp.path(), &idx, "", "p", true);
        job.program = "sleep".into();
        job.args = vec!["30".into()];
        let started = Instant::now();
        let err = run_job(&job, Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}

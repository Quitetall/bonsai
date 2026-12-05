//! `bonsai index --generate`: one SCIP index per Cargo workspace, Python project and
//! TypeScript project.
//!
//! rust-analyzer indexes one workspace at a time, and a repository often holds several (a
//! crate excluded from the root workspace, a fuzz target, a nested product). Each gets its own
//! `.bonsai/indexes/rust-<dir>.scip`; the loader rebases its paths onto the repository root.
//! Python projects go through scip-python (`python-<dir>.scip`) and TypeScript projects through
//! scip-typescript (`typescript-<dir>.scip`). An indexer that is missing, offline, times out or
//! fails is reported on stderr, with the last lines of its own error output, and skipped: the
//! package stays `coverage-unmeasured`, never faked.
//!
//! Two failures have a narrower retry. scip-python can crash (a stack overflow in its type
//! checker) while analysing installed third-party packages, so a failed Python project is
//! indexed again with no Python environment: its own code is still measured, references into
//! packages are not. A TypeScript project whose `tsconfig.json` `extends` a config that a
//! framework generates (SvelteKit's, before `svelte-kit sync`) has no compiler options, so it
//! is indexed again through a copy of its tsconfig without the `extends`.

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
    /// Extra environment variables for the process.
    pub env: Vec<(String, String)>,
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
        env: Vec::new(),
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
        env: Vec::new(),
    }
}

/// The scip-typescript job for the config at repository-relative `config` (`tsconfig.json` or
/// `jsconfig.json`, or the `package.json` of a package with neither), run in its directory. A
/// directory with no `tsconfig.json` gets `--infer-tsconfig`.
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
        env: Vec::new(),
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
        let ts = model.typescript();
        let with_files: BTreeSet<usize> = ts.files.values().filter_map(|f| f.package).collect();
        // A package with no source file is skipped (scip-typescript fails on it). One with no
        // tsconfig or jsconfig (plain JavaScript) is indexed from its `package.json`
        // directory with an inferred config.
        for config in ts
            .packages
            .iter()
            .enumerate()
            .filter(|(i, _)| with_files.contains(i))
            .map(|(_, p)| {
                p.tsconfig.clone().unwrap_or_else(|| match p.root.as_str() {
                    "" => "package.json".to_string(),
                    root => format!("{root}/package.json"),
                })
            })
        {
            let parent = config.rsplit_once('/').map_or("", |(d, _)| d);
            if seen.insert(parent.to_string()) {
                jobs.push(typescript_job(root, &dir, &config, installed));
            }
        }
    }
    jobs
}

/// Runs `job` to completion or until `timeout`, killing its whole process tree on a timeout.
fn run_job(job: &Job, timeout: Duration) -> Result<(), String> {
    let log = job.target.with_extension("scip.log");
    let result = run_logged(job, timeout, &log);
    let tail = error_tail(&log);
    let _ = std::fs::remove_file(&log);
    result.map_err(|e| {
        if tail.is_empty() {
            e
        } else {
            format!("{e}: {tail}")
        }
    })
}

/// The last few lines of an indexer's error output, without stack frames, on one line.
fn error_tail(log: &Path) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let mut lines: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("at ")
                && !l.starts_with("npm notice")
                && *l != "}"
                && *l != "{"
        })
        .map(|l| l.chars().take(200).collect())
        .collect();
    let keep = lines.len().saturating_sub(3);
    lines.drain(..keep);
    lines.join(" | ")
}

fn run_logged(job: &Job, timeout: Duration, log: &Path) -> Result<(), String> {
    // Both streams: scip-typescript reports its errors on stdout.
    let (stdout, stderr) = match std::fs::File::create(log) {
        Ok(f) => match f.try_clone() {
            Ok(g) => (Stdio::from(f), Stdio::from(g)),
            Err(_) => (Stdio::null(), Stdio::from(f)),
        },
        Err(_) => (Stdio::null(), Stdio::null()),
    };
    let mut cmd = Command::new(&job.program);
    cmd.args(&job.args)
        .envs(job.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&job.dir)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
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

/// The narrower retry for a failed `job`, with the files it needs written under `scratch`, and
/// how it differs; `None` when there is none.
fn fallback(job: &Job, scratch: &Path) -> Option<(Job, &'static str)> {
    let stem = job.target.file_stem()?.to_string_lossy().into_owned();
    let dir = scratch.join(stem);
    match job.lang {
        Lang::Python => {
            python_without_environment(job, &dir).map(|j| (j, "without installed packages"))
        }
        Lang::Typescript => {
            typescript_without_extends(job, &dir).map(|j| (j, "without its tsconfig `extends`"))
        }
        Lang::Rust => None,
    }
}

/// `job` with an empty package list and a `python` that cannot run, so scip-python analyses
/// only the project's own files.
#[cfg(unix)]
fn python_without_environment(job: &Job, dir: &Path) -> Option<Job> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).ok()?;
    for bin in ["python", "python3"] {
        let shim = dir.join(bin);
        std::fs::write(&shim, "#!/bin/sh\nexit 1\n").ok()?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).ok()?;
    }
    let environment = dir.join("environment.json");
    std::fs::write(&environment, "[]").ok()?;
    let mut retry = job.clone();
    let at = retry.args.iter().position(|a| a == "--output")?;
    retry.args.splice(
        at..at,
        [
            "--environment".to_string(),
            environment.to_string_lossy().into_owned(),
        ],
    );
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .ok()?;
    retry
        .env
        .push(("PATH".into(), path.to_string_lossy().into_owned()));
    Some(retry)
}

#[cfg(not(unix))]
fn python_without_environment(_: &Job, _: &Path) -> Option<Job> {
    None
}

/// `job` run against a copy of its `tsconfig.json` without `extends`, its paths made absolute.
/// `None` when the tsconfig has no `extends` or is not plain JSON.
fn typescript_without_extends(job: &Job, dir: &Path) -> Option<Job> {
    let text = std::fs::read_to_string(job.dir.join("tsconfig.json")).ok()?;
    let mut config: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&text).ok()?;
    config.remove("extends")?;
    let absolute = |v: &serde_json::Value| -> serde_json::Value {
        match v.as_str() {
            Some(p) => job.dir.join(p).to_string_lossy().into_owned().into(),
            None => v.clone(),
        }
    };
    for key in ["include", "exclude", "files"] {
        if let Some(serde_json::Value::Array(items)) = config.get(key) {
            let items = items.iter().map(absolute).collect();
            config.insert(key.into(), serde_json::Value::Array(items));
        }
    }
    if !config.contains_key("include") && !config.contains_key("files") {
        config.insert("include".into(), vec![absolute(&".".into())].into());
    }
    let options = config
        .entry("compilerOptions")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()?;
    for key in ["baseUrl", "rootDir"] {
        if let Some(v) = options.get(key).map(absolute) {
            options.insert(key.into(), v);
        }
    }
    options.insert("allowJs".into(), true.into());
    options.insert("noEmit".into(), true.into());
    std::fs::create_dir_all(dir).ok()?;
    let file = dir.join("tsconfig.json");
    std::fs::write(&file, serde_json::to_string(&config).ok()?).ok()?;
    let mut retry = job.clone();
    retry.args.push(file.to_string_lossy().into_owned());
    Some(retry)
}

/// Runs `job` and moves its index into place.
fn attempt(job: &Job, timeout: Duration) -> Result<(), String> {
    let partial = partial_of(&job.target);
    eprintln!("bonsai index: {} {}", job.program, job.args.join(" "));
    match run_job(job, timeout) {
        Ok(()) => std::fs::rename(&partial, &job.target)
            .map_err(|_| format!("{} wrote no index", job.program)),
        Err(reason) => {
            let _ = std::fs::remove_file(&partial);
            Err(reason)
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
    // Absolute: retries run inside each package directory and are given paths under it.
    let scratch = std::path::absolute(root.join(".bonsai/tmp/index"))?;
    let next = AtomicUsize::new(0);
    let written = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs_at_once.max(1) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(i) else { break };
                let label = format!("{} {}", job.lang.prefix(), job.shown);
                let mut result = attempt(job, timeout);
                if let Err(reason) = &result {
                    eprintln!("bonsai index: {label}: {reason}");
                    if let Some((retry, how)) = fallback(job, &scratch) {
                        eprintln!("bonsai index: {label}: retrying {how}");
                        result = attempt(&retry, timeout);
                        if let Err(reason) = &result {
                            eprintln!("bonsai index: {label}: {reason}");
                        }
                    }
                }
                if result.is_ok() {
                    written
                        .lock()
                        .expect("no worker panics")
                        .push(job.target.clone());
                }
            });
        }
    });
    let _ = std::fs::remove_dir_all(&scratch);
    if let Some(parent) = scratch.parent() {
        let _ = std::fs::remove_dir(parent); // only when empty
    }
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
        let plain = typescript_job(Path::new("/r"), idx, "preview/package.json", true);
        assert_eq!(plain.args[..2], ["index", "--infer-tsconfig"]);
        assert_eq!(plain.dir, Path::new("/r/preview"));
        assert!(plain.target.ends_with("typescript-preview.scip"));
    }

    /// Katana's `preview/`: a JavaScript package with no tsconfig or jsconfig.
    #[test]
    fn a_package_without_a_config_is_planned_with_an_inferred_one() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("preview");
        std::fs::create_dir_all(pkg.join("src")).unwrap();
        std::fs::write(pkg.join("package.json"), r#"{"name": "preview"}"#).unwrap();
        std::fs::write(pkg.join("src/a.js"), "export const a = 1;\n").unwrap();
        let mut model = bonsai_arch_model::RepoModel::load(tmp.path()).unwrap();
        let _ = model.typescript();
        let jobs = plan(tmp.path(), &[Lang::Typescript], &[], &model);
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        assert!(jobs[0].args.iter().any(|a| a == "--infer-tsconfig"));
        assert!(jobs[0].dir.ends_with("preview"));

        // A package with no source file at all is not an indexing job.
        let empty = tmp.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(empty.join("package.json"), r#"{"name": "empty"}"#).unwrap();
        std::fs::write(empty.join("tsconfig.json"), "{}").unwrap();
        let mut model = bonsai_arch_model::RepoModel::load(tmp.path()).unwrap();
        let _ = model.typescript();
        assert_eq!(plan(tmp.path(), &[Lang::Typescript], &[], &model).len(), 1);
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
    fn a_failing_indexer_reports_its_last_error_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let idx = tmp.path().join(INDEX_DIR);
        std::fs::create_dir_all(&idx).unwrap();
        let mut job = python_job(tmp.path(), &idx, "", "p", true);
        job.program = "sh".into();
        job.args = vec![
            "-c".into(),
            "echo 'RangeError: Maximum call stack size exceeded' >&2; echo '    at f (x.ts:1)' >&2; exit 1".into(),
        ];
        let err = run_job(&job, Duration::from_secs(30)).unwrap_err();
        assert!(
            err.ends_with(": RangeError: Maximum call stack size exceeded"),
            "{err}"
        );
    }

    /// scip-python crashing on installed packages: the retry has no environment and no python.
    #[cfg(unix)]
    #[test]
    fn a_failed_python_project_is_retried_without_installed_packages() {
        let tmp = tempfile::tempdir().unwrap();
        let idx = tmp.path().join(INDEX_DIR);
        let mut job = python_job(tmp.path(), &idx, "", "p", true);
        let partial = partial_of(&job.target);
        job.program = "sh".into();
        job.args = vec![
            "-c".into(),
            r#"[ "$1" = --environment ] && [ "$(cat "$2")" = "[]" ] && ! python3 -c 1 2>/dev/null && touch "$4""#.into(),
            "sh".into(),
            "--output".into(),
            partial.to_string_lossy().into_owned(),
        ];
        let out = generate_with(
            tmp.path(),
            &[job],
            &[Lang::Python],
            1,
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(out.len(), 1);
        assert!(
            !tmp.path().join(".bonsai/tmp").exists(),
            "scratch left behind"
        );
    }

    /// A tsconfig extending a generated config (`$app/tsconfig` before `svelte-kit sync`).
    #[cfg(unix)]
    #[test]
    fn a_failed_typescript_project_is_retried_without_its_extends() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("tsconfig.json"),
            r#"{"extends": "$app/tsconfig", "compilerOptions": {"strict": true}, "include": ["src"]}"#,
        )
        .unwrap();
        let idx = tmp.path().join(INDEX_DIR);
        let mut job = typescript_job(tmp.path(), &idx, "tsconfig.json", true);
        let partial = partial_of(&job.target);
        job.program = "sh".into();
        let src = tmp.path().join("src");
        job.args = vec![
            "-c".into(),
            format!(
                r#"[ -f "$3" ] && ! grep -q extends "$3" && grep -q '"{}"' "$3" && grep -q '"strict":true' "$3" && touch "$2""#,
                src.display()
            ),
            "sh".into(),
            "--output".into(),
            partial.to_string_lossy().into_owned(),
        ];
        let out = generate_with(
            tmp.path(),
            &[job],
            &[Lang::Typescript],
            1,
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn a_tsconfig_without_extends_has_no_retry() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("tsconfig.json"), r#"{"include": ["src"]}"#).unwrap();
        let idx = tmp.path().join(INDEX_DIR);
        let job = typescript_job(tmp.path(), &idx, "tsconfig.json", true);
        assert!(fallback(&job, &tmp.path().join("scratch")).is_none());
        let rust = rust_job(tmp.path(), &idx, "");
        assert!(fallback(&rust, &tmp.path().join("scratch")).is_none());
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

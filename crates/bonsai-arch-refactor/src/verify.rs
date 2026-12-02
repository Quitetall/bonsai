//! The check that decides whether an applied change stays: a command that must succeed in
//! the package directory, run under a timeout and an abort flag.

use crate::plan::{Language, Plan};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How a change is verified.
#[derive(Debug, Clone)]
pub enum VerifySpec {
    /// The language default: `cargo check --all-targets` for Rust, `compileall` and a type
    /// checker (when one is installed) for Python.
    Default,
    /// A shell command run in the package directory (`--verify` or `[refactor] verify`).
    Shell(String),
}

/// Why verification failed.
#[derive(Debug)]
pub enum VerifyFailure {
    /// The check ran and said no.
    Failed {
        /// What ran.
        command: String,
        /// The tail of its output.
        output: String,
    },
    /// The abort flag was raised while it ran.
    Aborted,
}

/// What the type checker said before the change, to compare after.
pub struct Baseline {
    errors: Option<usize>,
}

fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

/// Runs `argv` in `cwd`; `Ok(output)` when it exits 0.
fn run(
    argv: &[String],
    cwd: &Path,
    abort: &AtomicBool,
    timeout: Duration,
) -> Result<Vec<u8>, VerifyFailure> {
    let command = argv.join(" ");
    let fail = |output: String| VerifyFailure::Failed {
        command: command.clone(),
        output,
    };
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| fail(format!("cannot start: {e}")))?;
    let drain = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    };
    let out = drain(Box::new(child.stdout.take().expect("piped")));
    let err = drain(Box::new(child.stderr.take().expect("piped")));
    let deadline = Instant::now() + timeout;
    let kill_group = |pid: u32| {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{pid}")])
            .status();
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(fail(e.to_string())),
        }
        if abort.load(Ordering::SeqCst) {
            kill_group(child.id());
            let _ = child.wait();
            return Err(VerifyFailure::Aborted);
        }
        if Instant::now() >= deadline {
            kill_group(child.id());
            let _ = child.wait();
            return Err(fail(format!("timed out after {}s", timeout.as_secs())));
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let mut all = out.join().unwrap_or_default();
    all.extend(err.join().unwrap_or_default());
    if status.success() {
        Ok(all)
    } else {
        Err(fail(tail(&all)))
    }
}

fn checker() -> Option<String> {
    ["basedpyright", "pyright"].iter().find_map(|p| {
        std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(p).is_file()))
            .then(|| p.to_string())
    })
}

fn checker_errors(tool: &str, cwd: &Path, files: &[PathBuf]) -> Option<usize> {
    let mut cmd = Command::new(tool);
    cmd.arg("--outputjson").args(files).current_dir(cwd);
    let out = cmd.output().ok()?;
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    json["summary"]["errorCount"].as_u64().map(|n| n as usize)
}

/// A verifier bound to one plan.
pub struct Verifier<'a> {
    /// The repository root.
    pub root: &'a Path,
    /// The plan being verified.
    pub plan: &'a Plan,
    /// The configured check.
    pub spec: &'a VerifySpec,
    /// Raised by a signal handler.
    pub abort: &'a Arc<AtomicBool>,
    /// Longest the check may run.
    pub timeout: Duration,
}

impl Verifier<'_> {
    fn cwd(&self) -> PathBuf {
        self.root.join(&self.plan.package_root)
    }

    fn python_files(&self, touched: &[String]) -> Vec<PathBuf> {
        touched
            .iter()
            .filter(|f| f.ends_with(".py"))
            .map(|f| self.root.join(f))
            .collect()
    }

    /// Measured before the change (Python's type-checker error count), over the files that
    /// exist now.
    pub fn baseline(&self, touched_before: &[String]) -> Baseline {
        let errors = match (self.spec, self.plan.language) {
            (VerifySpec::Default, Language::Python) => checker().and_then(|tool| {
                checker_errors(&tool, &self.cwd(), &self.python_files(touched_before))
            }),
            _ => None,
        };
        Baseline { errors }
    }

    /// Runs the check against the changed tree.
    pub fn run(
        &self,
        touched_after: &[String],
        baseline: &Baseline,
    ) -> Result<String, VerifyFailure> {
        let abort: &AtomicBool = self.abort;
        match (self.spec, self.plan.language) {
            (VerifySpec::Shell(cmd), _) => {
                let argv = vec!["sh".to_string(), "-c".to_string(), cmd.clone()];
                run(&argv, &self.cwd(), abort, self.timeout)?;
                Ok(cmd.clone())
            }
            (VerifySpec::Default, Language::Rust) => {
                let argv: Vec<String> = ["cargo", "check", "--all-targets"]
                    .map(str::to_string)
                    .to_vec();
                run(&argv, &self.cwd(), abort, self.timeout)?;
                Ok(argv.join(" "))
            }
            (VerifySpec::Default, Language::Python) => {
                let files = self.python_files(touched_after);
                let mut argv: Vec<String> = ["python3", "-m", "compileall", "-q"]
                    .map(str::to_string)
                    .to_vec();
                argv.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
                run(&argv, self.root, abort, self.timeout)?;
                let mut ran = "python3 -m compileall".to_string();
                if let (Some(before), Some(tool)) = (baseline.errors, checker()) {
                    if let Some(after) = checker_errors(&tool, &self.cwd(), &files) {
                        if after > before {
                            return Err(VerifyFailure::Failed {
                                command: tool,
                                output: format!("type errors rose from {before} to {after}"),
                            });
                        }
                        ran.push_str(&format!(" + {tool}"));
                    }
                }
                Ok(ran)
            }
        }
    }
}

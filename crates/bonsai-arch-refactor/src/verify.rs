//! The check that decides whether an applied change stays: a command that must succeed in
//! the package directory, run under a timeout and an abort flag.

use crate::plan::{Language, Plan};
use std::io::Read;
#[cfg(unix)]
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
    /// checker (when one is installed) for Python; for TypeScript/JavaScript,
    /// `tsc --noEmit -p <tsconfig>` when the file has a `tsconfig.json` (`tsc` from
    /// `node_modules/.bin` at or above the package, else from `PATH`), else `node --check` on
    /// every changed JavaScript file. Without such a tool the move is refused.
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
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Its own process group, so a timeout or abort kills the whole tree it starts.
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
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
        #[cfg(unix)]
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{pid}")])
            .status();
        // Windows has no process groups to signal; taskkill /T ends the child's tree.
        #[cfg(windows)]
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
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

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(program).is_file()))
}

fn checker() -> Option<String> {
    ["basedpyright", "pyright"]
        .iter()
        .find(|p| on_path(p))
        .map(|p| p.to_string())
}

/// `tsc` from `node_modules/.bin` in `dir` or a directory above it up to `root`, else from
/// `PATH`, as `npx --no-install tsc` would find it.
fn find_tsc(root: &Path, dir: &Path) -> Option<String> {
    let mut at = Some(dir);
    while let Some(d) = at {
        let candidate = d.join("node_modules/.bin/tsc");
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
        if d == root {
            break;
        }
        at = d.parent();
    }
    on_path("tsc").then(|| "tsc".to_string())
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

    /// The default TypeScript/JavaScript commands, or why none can run.
    fn script_commands(&self, touched_after: &[String]) -> Result<Vec<Vec<String>>, String> {
        let config = self
            .plan
            .typescript
            .as_ref()
            .and_then(|t| t.tsconfig.as_ref());
        if let Some(config) = config {
            let tsc = find_tsc(self.root, &self.cwd()).ok_or_else(|| {
                format!("`{config}` needs `tsc`, which is in no node_modules/.bin and not on PATH")
            })?;
            let path = self.root.join(config).to_string_lossy().into_owned();
            return Ok(vec![vec![tsc, "--noEmit".into(), "-p".into(), path]]);
        }
        if !on_path("node") {
            return Err("there is no tsconfig.json, and `node` is not on PATH".to_string());
        }
        touched_after
            .iter()
            .map(|f| match crate::plan::ext(f) {
                "js" | "mjs" | "cjs" => Ok(vec![
                    "node".to_string(),
                    "--check".to_string(),
                    self.root.join(f).to_string_lossy().into_owned(),
                ]),
                _ => Err(format!(
                    "`{f}` has no tsconfig.json, and `node --check` reads only JavaScript"
                )),
            })
            .collect()
    }

    /// Whether the check can run at all; `Err` says why not. Asked before anything is written.
    pub fn ready(&self, touched_after: &[String]) -> Result<(), String> {
        match (self.spec, self.plan.language) {
            (VerifySpec::Default, Language::TypeScript) => {
                self.script_commands(touched_after).map(|_| ())
            }
            _ => Ok(()),
        }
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
            (VerifySpec::Default, Language::TypeScript) => {
                let commands =
                    self.script_commands(touched_after)
                        .map_err(|why| VerifyFailure::Failed {
                            command: "(no verifier)".to_string(),
                            output: why,
                        })?;
                for argv in &commands {
                    run(argv, &self.cwd(), abort, self.timeout)?;
                }
                let shown = match commands.first() {
                    Some(argv) if argv.get(1).is_some_and(|a| a == "--noEmit") => argv.join(" "),
                    _ => format!("node --check ({} file(s))", commands.len()),
                };
                Ok(shown)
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

//! Running witness commands.

use bonsai_arch_config::{Blueprint, WitnessResult};
use std::io::Write;
use std::path::Path;
use std::process::Command;

/// Lines of a failing witness's output kept in its result when the output is captured.
const FAILURE_TAIL_LINES: usize = 20;

/// Runs each witness command with `sh -c` at `root`. A witness's own output goes to stderr,
/// never stdout, so it cannot corrupt a machine-readable report printed by the caller.
pub fn run_witnesses(blueprint: &Blueprint, root: &Path) -> Vec<WitnessResult> {
    run(blueprint, root, true)
}

/// Runs each witness like [`run_witnesses`] but prints nothing: a passing witness leaves no
/// trace, and a failing one carries the last lines of its output in its `detail`. For the
/// gate, whose output is its findings.
pub fn run_witnesses_captured(blueprint: &Blueprint, root: &Path) -> Vec<WitnessResult> {
    run(blueprint, root, false)
}

fn run(blueprint: &Blueprint, root: &Path, echo: bool) -> Vec<WitnessResult> {
    blueprint
        .witnesses
        .iter()
        .map(|witness| {
            let failed = |detail: String| WitnessResult {
                id: witness.id.clone(),
                passed: false,
                detail,
            };
            if witness.command.trim().is_empty() {
                return failed("witness command is empty".into());
            }
            match Command::new("sh")
                .args(["-c", &witness.command])
                .current_dir(root)
                .output()
            {
                Ok(out) => {
                    if echo {
                        let mut err = std::io::stderr().lock();
                        let _ = err.write_all(&out.stdout);
                        let _ = err.write_all(&out.stderr);
                    }
                    if out.status.success() {
                        WitnessResult {
                            id: witness.id.clone(),
                            passed: true,
                            detail: String::new(),
                        }
                    } else if echo {
                        failed(format!("command exited with {}", out.status))
                    } else {
                        failed(format!(
                            "command exited with {}{}",
                            out.status,
                            tail(&out.stdout, &out.stderr)
                        ))
                    }
                }
                Err(error) => failed(error.to_string()),
            }
        })
        .collect()
}

/// The last [`FAILURE_TAIL_LINES`] non-empty lines of a command's output, each on its own
/// indented line; empty when the command printed nothing.
fn tail(stdout: &[u8], stderr: &[u8]) -> String {
    let text = [stdout, stderr].map(String::from_utf8_lossy).join("\n");
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(FAILURE_TAIL_LINES);
    lines[start..]
        .iter()
        .map(|l| format!("\n    {l}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::tail;

    #[test]
    fn tail_keeps_the_last_lines_of_both_streams() {
        let out: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        let got = tail(out.as_bytes(), b"\nboom\n");
        assert!(got.starts_with("\n    line 12\n"), "{got}");
        assert!(got.ends_with("\n    line 30\n    boom"), "{got}");
        assert_eq!(got.lines().count(), 21);
        assert_eq!(tail(b"", b""), "");
    }
}

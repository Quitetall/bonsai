//! Running witness commands.

use bonsai_arch_config::{Blueprint, WitnessResult};
use std::io::Write;
use std::path::Path;
use std::process::Command;

/// Runs each witness command with `sh -c` at `root`. A witness's own output goes to stderr,
/// never stdout, so it cannot corrupt a machine-readable report printed by the caller.
pub fn run_witnesses(blueprint: &Blueprint, root: &Path) -> Vec<WitnessResult> {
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
                    let mut err = std::io::stderr().lock();
                    let _ = err.write_all(&out.stdout);
                    let _ = err.write_all(&out.stderr);
                    if out.status.success() {
                        WitnessResult {
                            id: witness.id.clone(),
                            passed: true,
                            detail: String::new(),
                        }
                    } else {
                        failed(format!("command exited with {}", out.status))
                    }
                }
                Err(error) => failed(error.to_string()),
            }
        })
        .collect()
}

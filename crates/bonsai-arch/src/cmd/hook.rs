//! `bonsai hook`: the automatic pre-commit gate.
//!
//! Once installed, every commit runs `bonsai check --staged`. The hook composes into an
//! existing pre-commit hook instead of replacing it, and `uninstall` removes only the block
//! Bonsai added.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The line that marks the Bonsai-managed block.
const HOOK_MARK: &str = "# bonsai-managed pre-commit hook";

/// What `bonsai hook` does to the pre-commit gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    /// Write or extend the git pre-commit hook so it runs `bonsai check --staged` (default).
    Install,
    /// Report whether the hook is installed.
    Status,
    /// Remove the Bonsai-managed block.
    Uninstall,
}

/// Arguments of `bonsai hook`.
#[derive(clap::Args)]
pub struct Args {
    /// What to do.
    #[arg(value_enum, default_value = "install")]
    action: Action,
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The block appended to the hook. Guarded by `command -v bonsai`, so a contributor without
/// Bonsai is not blocked; CI covers them.
fn block() -> String {
    format!(
        "\n{HOOK_MARK}\n# Blocks a commit that regresses structure, leanness, or a level contract.\n# --staged scopes file-level findings to the addition; repo-wide gates still apply.\nif command -v bonsai >/dev/null 2>&1; then\n    bonsai check --staged --quiet --root \"$(git rev-parse --show-toplevel)\" || exit 1\nfi\n"
    )
}

/// Runs `bonsai hook`.
pub fn run(args: &Args) -> Result<ExitCode> {
    let hook = hooks_dir(&args.root)?.join("pre-commit");
    let ours = |p: &Path| std::fs::read_to_string(p).is_ok_and(|s| s.contains(HOOK_MARK));
    match args.action {
        Action::Install => install(&hook, ours(&hook))?,
        Action::Status => {
            if hook.exists() && ours(&hook) {
                println!("bonsai hook: INSTALLED at {}", hook.display());
            } else if hook.exists() {
                println!(
                    "bonsai hook: a NON-bonsai pre-commit hook is present at {}",
                    hook.display()
                );
            } else {
                println!("bonsai hook: not installed — run `bonsai hook install`");
            }
        }
        Action::Uninstall => uninstall(&hook, ours(&hook))?,
    }
    Ok(ExitCode::SUCCESS)
}

fn install(hook: &Path, is_ours: bool) -> Result<()> {
    if hook.exists() && is_ours {
        println!("bonsai hook: already installed at {}", hook.display());
    } else if hook.exists() {
        // Compose into the contributor's hook; never replace it.
        let mut existing = std::fs::read_to_string(hook)
            .map_err(|e| format!("reading {}: {e}", hook.display()))?;
        if !existing.ends_with('\n') {
            existing.push('\n');
        }
        write_executable(hook, &format!("{existing}{}", block()))?;
        println!(
            "bonsai hook: appended the gate to your existing {}",
            hook.display()
        );
    } else {
        write_executable(hook, &format!("#!/bin/sh{}", block()))?;
        println!("bonsai hook: installed → {}", hook.display());
    }
    println!("  every commit now runs `bonsai check --staged` (placement · layering · contracts · ratchet).");
    Ok(())
}

fn uninstall(hook: &Path, is_ours: bool) -> Result<()> {
    if !hook.exists() || !is_ours {
        println!("bonsai hook: nothing to remove (no bonsai-managed hook).");
        return Ok(());
    }
    let text = std::fs::read_to_string(hook)?;
    let Some(pos) = text.find(HOOK_MARK) else {
        return Ok(());
    };
    let head = text[..pos].trim_end();
    if head.is_empty() || head == "#!/bin/sh" {
        std::fs::remove_file(hook)?;
        println!("bonsai hook: removed {}", hook.display());
    } else {
        // Strip only our block; keep the contributor's hook.
        std::fs::write(hook, format!("{head}\n"))?;
        println!(
            "bonsai hook: removed the bonsai block from {}",
            hook.display()
        );
    }
    Ok(())
}

/// The git hooks directory of `root`, honoring worktrees and submodules (where `.git` is a
/// file), via `git rev-parse --git-path hooks`.
fn hooks_dir(root: &Path) -> Result<PathBuf> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--git-path", "hooks"])
        .output()
        .map_err(|e| {
            format!("running `git rev-parse --git-path hooks` (is git installed?): {e}")
        })?;
    if !out.status.success() {
        return Err(format!("not a git repository at {}", root.display()).into());
    }
    let rel = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let dir = root.join(rel);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn write_executable(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).map_err(|e| format!("writing {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms)
            .map_err(|e| format!("chmod +x {}: {e}", path.display()))?;
    }
    Ok(())
}

//! `bonsai docs`: run the repository's own docs composer.

use bonsai_arch_config::{Config, ConfigFile, CONFIG_FILE};
use std::path::PathBuf;
use std::process::ExitCode;

/// Arguments of `bonsai docs`.
#[derive(clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, default_value = ".")]
    root: PathBuf,
}

/// Runs the `[docs] compose` command at the repository root. Bonsai has no composer of its
/// own, so a repository without one is an error.
pub fn run(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let path = args.root.join(CONFIG_FILE);
    let config = if path.is_file() {
        ConfigFile::load(&path)?.config
    } else {
        Config::default()
    };
    let Some(docs) = config.docs else {
        return Err(
            "no [docs] compose command in bonsai.toml; Bonsai has no built-in composer".into(),
        );
    };
    let compose = docs.compose;
    let parts: Vec<&str> = compose.split_whitespace().collect();
    let Some((program, rest)) = parts.split_first() else {
        return Err("empty docs.compose command".into());
    };
    println!("bonsai docs: {compose}");
    let status = std::process::Command::new(program)
        .args(rest)
        .current_dir(&args.root)
        .status()
        .map_err(|e| format!("running docs compose: {compose}: {e}"))?;
    if status.success() {
        Ok(ExitCode::SUCCESS)
    } else {
        Err(format!("docs compose failed (exit {:?})", status.code()).into())
    }
}

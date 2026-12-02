//! `bonsai blueprint`: validate, diff, verify, lock, check and scaffold a blueprint.

use bonsai_arch_blueprint as bp;
use bonsai_arch_config::{Blueprint, BlueprintLock, WitnessResult};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// `bonsai blueprint` subcommands.
#[derive(clap::Subcommand)]
pub enum Action {
    /// Parse and validate a blueprint; print its id and shape digest.
    Validate { blueprint: PathBuf },
    /// Classify a change as implementation-only or a new logical shape.
    Diff {
        old: PathBuf,
        new: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run every declared witness and save the results.
    Verify {
        blueprint: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long, default_value = "bonsai.witnesses.json")]
        out: PathBuf,
    },
    /// Freeze a locked, verified blueprint.
    Lock {
        blueprint: PathBuf,
        #[arg(long)]
        results: PathBuf,
        #[arg(long, default_value = "bonsai.blueprint.lock.json")]
        out: PathBuf,
    },
    /// Fail when a blueprint no longer matches its lock.
    Check {
        blueprint: PathBuf,
        #[arg(long)]
        lock: PathBuf,
    },
    /// Write contract stubs for each slot, never overwriting a file.
    Scaffold {
        blueprint: PathBuf,
        #[arg(long, value_enum)]
        language: Language,
        #[arg(long)]
        out: PathBuf,
    },
}

/// Scaffold languages.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Language {
    Rust,
    Python,
    C,
    Typescript,
}

/// Runs one blueprint subcommand.
pub fn run(action: Action) -> Result<ExitCode> {
    match action {
        Action::Validate { blueprint } => {
            let value = load_valid(&blueprint)?;
            println!("{} {}", value.meta.id, bp::shape_digest(&value));
        }
        Action::Diff { old, new, json } => {
            let diff = bp::ShapeDiff::between(&load_valid(&old)?, &load_valid(&new)?);
            if json {
                println!("{}", serde_json::to_string_pretty(&diff)?);
            } else {
                println!(
                    "{:?}: {} -> {}",
                    diff.class, diff.old_digest, diff.new_digest
                );
            }
        }
        Action::Verify {
            blueprint,
            root,
            out,
        } => {
            let value = load_valid(&blueprint)?;
            let results = bp::run_witnesses(&value, &root);
            write(&out, &WitnessResult::to_text(&results))?;
            for r in &results {
                let detail = if r.detail.is_empty() {
                    String::new()
                } else {
                    format!(": {}", r.detail)
                };
                println!(
                    "{} {}{detail}",
                    if r.passed { "PASS" } else { "FAIL" },
                    r.id
                );
            }
            if results.iter().any(|r| !r.passed) {
                return Err("witnesses failed".into());
            }
        }
        Action::Lock {
            blueprint,
            results,
            out,
        } => {
            let value = Blueprint::load(&blueprint)?;
            let results = WitnessResult::load_all(&results)?;
            let lock = bp::create_lock(&value, &results)?;
            write(&out, &lock.to_text())?;
            println!("locked {} at {}", lock.blueprint_id, lock.shape_digest);
        }
        Action::Check { blueprint, lock } => {
            let value = Blueprint::load(&blueprint)?;
            let errors = bp::check_lock(&BlueprintLock::load(&lock)?, &value);
            if !errors.is_empty() {
                return Err(format!("blueprint lock failed:\n- {}", errors.join("\n- ")).into());
            }
            println!("{}: locked shape intact", value.meta.id);
        }
        Action::Scaffold {
            blueprint,
            language,
            out,
        } => {
            let value = load_valid(&blueprint)?;
            let language = match language {
                Language::Rust => bp::ScaffoldLanguage::Rust,
                Language::Python => bp::ScaffoldLanguage::Python,
                Language::C => bp::ScaffoldLanguage::C,
                Language::Typescript => bp::ScaffoldLanguage::TypeScript,
            };
            let files = bp::scaffold_files(&value, language);
            let existing: Vec<String> = files
                .iter()
                .map(|f| out.join(&f.relative_path))
                .filter(|p| p.exists())
                .map(|p| p.display().to_string())
                .collect();
            if !existing.is_empty() {
                return Err(format!(
                    "refusing to overwrite scaffold files: {}",
                    existing.join(", ")
                )
                .into());
            }
            std::fs::create_dir_all(&out)?;
            for file in files {
                let path = out.join(&file.relative_path);
                // create_new: a file appearing since the check above is still not overwritten.
                use std::io::Write;
                std::fs::File::create_new(&path)
                    .and_then(|mut f| f.write_all(file.content.as_bytes()))
                    .map_err(|e| format!("writing scaffold {}: {e}", path.display()))?;
                println!("created {}", path.display());
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn load_valid(path: &Path) -> Result<Blueprint> {
    let value = Blueprint::load(path)?;
    let errors = bp::validate(&value);
    if !errors.is_empty() {
        return Err(format!("invalid blueprint:\n- {}", errors.join("\n- ")).into());
    }
    Ok(value)
}

fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).map_err(|e| format!("writing {}: {e}", path.display()).into())
}

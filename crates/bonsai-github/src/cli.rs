//! The `bonsai-github` command line: `init`, `check`, `plan`, `apply`, `doctor`.
//!
//! Exit status: 0 when the command succeeded (for `check`, when compliance is `Pass`),
//! non-zero otherwise. `apply` mutates GitHub only with `--confirm`.

use crate::checks::{evaluate, local::add_local_drift};
use crate::client::GithubClient;
use crate::managed::{init, validate_managed_files};
use crate::output::{print_report, reconciliation_steps, Format};
use crate::profile::{load_policy, GithubPolicy, Profile};
use crate::report::{unknown_report, ComplianceReport, Verdict};
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

/// Arguments of the `bonsai-github` binary.
#[derive(Parser)]
#[command(
    name = "bonsai-github",
    version,
    about = "Check, scaffold, plan, and explicitly apply standard GitHub repository protections"
)]
pub struct Cli {
    /// The command to run.
    #[command(subcommand)]
    pub action: Action,
}

/// A `bonsai-github` command.
#[derive(Subcommand)]
pub enum Action {
    /// Scaffold an immutable standard-v1 policy and trusted GitHub workflow.
    Init {
        /// Repository root.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Canonical owner/repository identity.
        #[arg(long)]
        repo: String,
        /// Add governed-v1 Warrant prompt; OpenWarrant remains report-only until qualified.
        #[arg(long)]
        governed: bool,
        /// Optional GitHub user/team principals for a managed CODEOWNERS file.
        #[arg(long = "codeowner")]
        codeowners: Vec<String>,
    },
    /// Read GitHub settings and managed files. Fail/unknown is non-zero.
    Check {
        /// Repository root.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Root holding protected-base bonsai.toml policy. Defaults to --root.
        #[arg(long)]
        policy_root: Option<PathBuf>,
        /// Report format.
        #[arg(long, value_enum, default_value = "text")]
        format: Format,
    },
    /// Show remote drift and intended standard-v1 reconciliation without mutating GitHub.
    Plan {
        /// Repository root.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Report format.
        #[arg(long, value_enum, default_value = "text")]
        format: Format,
    },
    /// Reconcile only Bonsai-owned standard-v1 settings. Requires explicit confirmation.
    Apply {
        /// Repository root.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Required to mutate GitHub.
        #[arg(long)]
        confirm: bool,
    },
    /// Diagnose policy and credential discovery without contacting or changing GitHub.
    Doctor {
        /// Repository root.
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
}

/// Runs one command.
pub fn run(cli: Cli) -> Result<()> {
    match cli.action {
        Action::Init {
            root,
            repo,
            governed,
            codeowners,
        } => cmd_init(&root, repo, governed, codeowners),
        Action::Check {
            root,
            policy_root,
            format,
        } => cmd_check(&root, policy_root.as_deref(), format),
        Action::Plan { root, format } => cmd_plan(&root, format),
        Action::Apply { root, confirm } => cmd_apply(&root, confirm),
        Action::Doctor { root } => cmd_doctor(&root),
    }
}

fn cmd_init(root: &Path, repo: String, governed: bool, codeowners: Vec<String>) -> Result<()> {
    let mut policy = GithubPolicy::standard(repo);
    if governed {
        policy.profile = Profile::GovernedV1;
    }
    policy.codeowners = codeowners;
    let created = init(root, &policy)?;
    println!(
        "GitHub policy {} initialized for {}",
        policy.profile.as_str(),
        policy.repository
    );
    for path in created {
        println!("  created {}", path.display());
    }
    println!("Next: configure BONSAI_GITHUB_APP_ID and BONSAI_GITHUB_APP_PRIVATE_KEY GitHub secrets, then run `bonsai-github plan`.");
    Ok(())
}

/// Observes the remote and evaluates it, or reports `github-auth-unknown` without a token.
fn remote_report(client: &GithubClient, policy: &GithubPolicy) -> Result<ComplianceReport> {
    Ok(if client.has_token() {
        evaluate(policy, &client.observe(policy)?)
    } else {
        unknown_report(policy, "github-auth-unknown")
    })
}

fn cmd_check(root: &Path, policy_root: Option<&Path>, format: Format) -> Result<()> {
    let policy_root = policy_root.unwrap_or(root);
    let policy = load_policy(policy_root)?;
    let client = GithubClient::from_env()?;
    let mut report = remote_report(&client, &policy)?;
    add_local_drift(&mut report, root, policy_root, &policy);
    print_report(&report, format);
    anyhow::ensure!(
        report.verdict == Verdict::Pass,
        "GitHub compliance is {:?}",
        report.verdict
    );
    Ok(())
}

fn cmd_plan(root: &Path, format: Format) -> Result<()> {
    let policy = load_policy(root)?;
    let client = GithubClient::from_env()?;
    let mut report = remote_report(&client, &policy)?;
    add_local_drift(&mut report, root, root, &policy);
    print_report(&report, format);
    if report.verdict != Verdict::Pass {
        for line in reconciliation_steps(&report) {
            println!("{line}");
        }
        println!("No mutation performed. Reconcile with `bonsai-github apply --confirm` after reviewing this plan.");
    }
    Ok(())
}

fn cmd_apply(root: &Path, confirm: bool) -> Result<()> {
    anyhow::ensure!(
        confirm,
        "refusing GitHub mutation without --confirm; inspect first with `bonsai-github plan`"
    );
    let policy = load_policy(root)?;
    let local_drift = validate_managed_files(root, &policy);
    anyhow::ensure!(
        local_drift.is_empty(),
        "refusing GitHub mutation while managed files drift: {}",
        local_drift.join(", ")
    );
    let client = GithubClient::from_env()?;
    client.apply(&policy)?;
    let mut report = evaluate(&policy, &client.observe(&policy)?);
    add_local_drift(&mut report, root, root, &policy);
    print_report(&report, Format::Text);
    anyhow::ensure!(
        report.verdict == Verdict::Pass,
        "GitHub apply completed but standard-v1 is not established"
    );
    Ok(())
}

fn cmd_doctor(root: &Path) -> Result<()> {
    let policy = load_policy(root)?;
    println!(
        "policy: {} for {}",
        policy.profile.as_str(),
        policy.repository
    );
    println!(
        "credential: {}",
        if std::env::var("BONSAI_GITHUB_TOKEN").is_ok() {
            "BONSAI_GITHUB_TOKEN"
        } else if std::env::var("GITHUB_TOKEN").is_ok() {
            "GITHUB_TOKEN"
        } else {
            "missing (expected GitHub App installation token or fine-grained token)"
        }
    );
    println!("GitHub App workflow secrets: BONSAI_GITHUB_APP_ID, BONSAI_GITHUB_APP_PRIVATE_KEY");
    Ok(())
}

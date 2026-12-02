//! The GitHub policy: the `[github]` table of `bonsai.toml`, parsed and validated here
//! because `bonsai-arch-config` keeps that table raw so this crate owns its schema.

use anyhow::{bail, Context, Result};
use bonsai_arch_config::{Config, ConfigFile, CONFIG_FILE};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The standard profile name.
pub const STANDARD_PROFILE: &str = "standard-v1";
/// The governed profile name (standard plus a Warrant prompt).
pub const GOVERNED_PROFILE: &str = "governed-v1";
/// Name of the Bonsai-owned ruleset.
pub const RULESET_NAME: &str = "bonsai-standard-v1";
/// The status check the ruleset requires.
pub const REQUIRED_CHECK: &str = "bonsai compliance";
/// The only accepted source for the pinned Bonsai build.
pub const CANONICAL_SOURCE: &str = "github:Quitetall/bonsai";
/// The default pinned Bonsai revision.
pub const CANONICAL_REVISION: &str = "97c29b5a1994a727ed566b556c26165b3f80c11d";

/// A compliance profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    /// `standard-v1`.
    #[serde(rename = "standard-v1")]
    StandardV1,
    /// `governed-v1`.
    #[serde(rename = "governed-v1")]
    GovernedV1,
}

impl Profile {
    /// Parses a profile name; anything but the two known names is an error.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            STANDARD_PROFILE => Ok(Self::StandardV1),
            GOVERNED_PROFILE => Ok(Self::GovernedV1),
            _ => bail!("unsupported GitHub compliance profile '{value}'; expected {STANDARD_PROFILE} or {GOVERNED_PROFILE}"),
        }
    }

    /// The profile's name as written in `bonsai.toml`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StandardV1 => STANDARD_PROFILE,
            Self::GovernedV1 => GOVERNED_PROFILE,
        }
    }
}

/// The `[github]` policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubPolicy {
    /// The profile to enforce.
    pub profile: Profile,
    /// Canonical `owner/repo` identity.
    pub repository: String,
    /// Expected default branch, when pinned.
    #[serde(default)]
    pub default_branch: Option<String>,
    /// Source of the Bonsai build the workflow runs; must be [`CANONICAL_SOURCE`].
    #[serde(default = "canonical_source")]
    pub bonsai_source: String,
    /// Full commit SHA of the Bonsai build the workflow runs.
    #[serde(default = "canonical_revision")]
    pub bonsai_revision: String,
    /// Explicit owners only. Bonsai never invents a user/team principal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codeowners: Vec<String>,
}

fn canonical_source() -> String {
    CANONICAL_SOURCE.into()
}
fn canonical_revision() -> String {
    CANONICAL_REVISION.into()
}

impl GithubPolicy {
    /// A `standard-v1` policy for `repository` with canonical pins and no codeowners.
    pub fn standard(repository: String) -> Self {
        Self {
            profile: Profile::StandardV1,
            repository,
            default_branch: None,
            bonsai_source: canonical_source(),
            bonsai_revision: canonical_revision(),
            codeowners: Vec::new(),
        }
    }

    /// Reads the policy from a parsed [`Config`]; `None` when it has no `[github]` table.
    pub fn from_config(config: &Config) -> Result<Option<Self>> {
        config
            .github
            .clone()
            .map(|table| {
                toml::Value::Table(table)
                    .try_into::<Self>()
                    .context("invalid [github] table")
            })
            .transpose()
    }

    /// Rejects identities and pins that could be spoofed or injected into generated files.
    pub fn validate(&self) -> Result<()> {
        let (owner, repo) = self
            .repository
            .split_once('/')
            .ok_or_else(|| anyhow::anyhow!("github.repository must be owner/repo"))?;
        anyhow::ensure!(
            github_name_component(owner) && github_name_component(repo),
            "github.repository must be owner/repo"
        );
        anyhow::ensure!(
            self.codeowners.iter().all(|owner| valid_codeowner(owner)),
            "github.codeowners must contain GitHub @user or @organization/team principals"
        );
        anyhow::ensure!(
            self.bonsai_source == CANONICAL_SOURCE,
            "github.bonsai_source must be canonical public source {CANONICAL_SOURCE}"
        );
        anyhow::ensure!(
            self.bonsai_revision.len() == 40
                && self
                    .bonsai_revision
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit()),
            "github.bonsai_revision must be a full 40-character commit SHA"
        );
        Ok(())
    }
}

fn github_name_component(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn valid_codeowner(value: &str) -> bool {
    let Some(value) = value.strip_prefix('@') else {
        return false;
    };
    let mut segments = value.split('/');
    let Some(first) = segments.next() else {
        return false;
    };
    github_name_component(first) && segments.all(github_name_component)
}

/// Loads and validates the policy from `<root>/bonsai.toml`. A missing file or a file
/// without `[github]` is the same error: there is no policy to enforce.
pub fn load_policy(root: &Path) -> Result<GithubPolicy> {
    let path = root.join(CONFIG_FILE);
    let missing = || {
        anyhow::anyhow!(
            "no [github] policy in {}; run `bonsai-github init` first",
            path.display()
        )
    };
    if !path.exists() {
        return Err(missing());
    }
    let file = ConfigFile::load(&path)?;
    let policy = GithubPolicy::from_config(&file.config)?.ok_or_else(missing)?;
    policy.validate()?;
    Ok(policy)
}

/// The TOML block `init` appends to `bonsai.toml`.
pub fn policy_block(policy: &GithubPolicy) -> String {
    #[derive(Serialize)]
    struct PolicyToml<'a> {
        github: &'a GithubPolicy,
    }
    format!(
        "\n{}",
        toml::to_string(&PolicyToml { github: policy }).expect("GithubPolicy serializes into TOML")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn only_standard_or_governed_profile_names_are_accepted() {
        assert_eq!(Profile::parse("standard-v1").unwrap(), Profile::StandardV1);
        assert_eq!(Profile::parse("governed-v1").unwrap(), Profile::GovernedV1);
        assert!(Profile::parse("minimal").is_err());
    }

    #[test]
    fn validate_rejects_injection_bad_pins_and_foreign_sources() {
        let mut policy = GithubPolicy::standard("example/widget".into());
        assert!(policy.validate().is_ok());
        policy.repository = "example/widget\n[evil]".into();
        assert!(policy.validate().is_err());
        policy.repository = "noslash".into();
        assert!(policy.validate().is_err());

        let mut policy = GithubPolicy::standard("example/widget".into());
        policy.codeowners = vec!["@team\n[evil]".into()];
        assert!(policy.validate().is_err());
        policy.codeowners = vec!["nobody".into()];
        assert!(policy.validate().is_err());
        policy.codeowners = vec!["@example/maintainers".into(), "@alice".into()];
        assert!(policy.validate().is_ok());

        let mut policy = GithubPolicy::standard("example/widget".into());
        policy.bonsai_source = "github:attacker/bonsai".into();
        assert!(policy.validate().is_err());
        let mut policy = GithubPolicy::standard("example/widget".into());
        policy.bonsai_revision = "main".into();
        assert!(policy.validate().is_err());
    }

    #[test]
    fn policy_parses_from_the_github_table_with_defaults() {
        let config =
            Config::parse("[github]\nprofile = \"governed-v1\"\nrepository = \"a/b\"\n").unwrap();
        let policy = GithubPolicy::from_config(&config).unwrap().unwrap();
        assert_eq!(policy.profile, Profile::GovernedV1);
        assert_eq!(policy.bonsai_revision, CANONICAL_REVISION);
        assert!(policy.codeowners.is_empty());
        assert!(GithubPolicy::from_config(&Config::parse("").unwrap())
            .unwrap()
            .is_none());
    }

    #[test]
    fn policy_block_round_trips() {
        let mut policy = GithubPolicy::standard("a/b".into());
        policy.codeowners = vec!["@a/b".into()];
        let config = Config::parse(&policy_block(&policy)).unwrap();
        assert_eq!(GithubPolicy::from_config(&config).unwrap().unwrap(), policy);
    }

    #[test]
    fn load_policy_reports_a_missing_policy() {
        let dir = tempdir().unwrap();
        let err = load_policy(dir.path()).unwrap_err().to_string();
        assert!(err.contains("no [github] policy"), "{err}");
        std::fs::write(dir.path().join("bonsai.toml"), "[bonsai]\nversion = 1\n").unwrap();
        assert!(load_policy(dir.path())
            .unwrap_err()
            .to_string()
            .contains("no [github] policy"));
    }
}

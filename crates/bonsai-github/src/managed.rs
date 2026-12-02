//! The files Bonsai owns in a governed repository: the trusted-base workflow, PR template,
//! Dependabot config, security policy and optional CODEOWNERS. `init` writes them;
//! [`validate_managed_files`] reports any that drifted from the expected bytes.
//!
//! The workflow template is pinned to the Bonsai revision named by the policy and invokes
//! `bonsai github check`, the legacy command line that revision builds. Its bytes are
//! compared exactly, so it must not change without a new pinned revision.

use crate::profile::{policy_block, GithubPolicy, Profile, CANONICAL_SOURCE};
use anyhow::{Context, Result};
use bonsai_arch_config::{ConfigFile, CONFIG_FILE};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every managed file, keyed by its path relative to the repository root.
pub fn managed_files(policy: &GithubPolicy) -> BTreeMap<PathBuf, String> {
    let mut files = BTreeMap::new();
    files.insert(
        PathBuf::from(".github/workflows/bonsai-compliance.yml"),
        workflow(policy),
    );
    files.insert(
        PathBuf::from(".github/pull_request_template.md"),
        pr_template(policy),
    );
    files.insert(PathBuf::from(".github/dependabot.yml"), dependabot());
    files.insert(PathBuf::from("SECURITY.md"), security());
    if !policy.codeowners.is_empty() {
        files.insert(
            PathBuf::from(".github/CODEOWNERS"),
            format!("* {}\n", policy.codeowners.join(" ")),
        );
    }
    files
}

/// Scaffolds the policy block and every managed file under `root`. Refuses to overwrite a
/// managed file or an existing `[github]` table.
pub fn init(root: &Path, policy: &GithubPolicy) -> Result<Vec<PathBuf>> {
    policy.validate()?;
    let config = root.join(CONFIG_FILE);
    let existing = std::fs::read_to_string(&config)
        .with_context(|| format!("reading {}", config.display()))?;
    anyhow::ensure!(
        !existing.lines().any(|line| line.trim() == "[github]"),
        "GitHub policy already exists in {}",
        config.display()
    );
    let files = managed_files(policy);
    let occupied: Vec<_> = files
        .keys()
        .map(|relative| root.join(relative))
        .filter(|path| path.exists())
        .collect();
    anyhow::ensure!(
        occupied.is_empty(),
        "refusing to overwrite managed files: {}",
        occupied
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (relative, body) in &files {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, body).with_context(|| format!("writing {}", path.display()))?;
    }
    std::fs::write(
        &config,
        format!("{}{}", existing.trim_end(), policy_block(policy)),
    )
    .with_context(|| format!("writing {}", config.display()))?;
    Ok(files.keys().cloned().collect())
}

/// Rules (`github-managed-file:<path>`) for every managed file that is missing or edited.
pub fn validate_managed_files(root: &Path, policy: &GithubPolicy) -> Vec<String> {
    let expected = managed_files(policy);
    expected
        .into_iter()
        .filter_map(|(relative, body)| {
            let path = root.join(&relative);
            match std::fs::read_to_string(&path) {
                Ok(actual) if actual == body => None,
                _ => Some(format!("github-managed-file:{}", relative.display())),
            }
        })
        .collect()
}

/// A trusted-base workflow evaluates a PR checkout as data. The candidate may not replace the
/// profile, repository identity, or pinned Bonsai revision that the protected base selected.
pub fn candidate_policy_drift(root: &Path, policy: &GithubPolicy) -> Option<String> {
    let text = std::fs::read_to_string(root.join(CONFIG_FILE)).ok()?;
    let file = ConfigFile::parse_at(&root.join(CONFIG_FILE), &text).ok()?;
    match GithubPolicy::from_config(&file.config).ok().flatten() {
        Some(candidate) if candidate == *policy => None,
        _ => Some("github-policy-drift".into()),
    }
}

fn workflow(_policy: &GithubPolicy) -> String {
    format!(
        r#"name: Bonsai compliance

on:
  pull_request_target:
  push:

permissions:
  contents: read
  pull-requests: read

jobs:
  compliance:
    name: bonsai compliance
    runs-on: ubuntu-latest
    timeout-minutes: 20
    steps:
      - uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6
        with:
          ref: ${{{{ github.event.pull_request.base.sha || github.sha }}}}
          fetch-depth: 0
          persist-credentials: false
      - uses: actions/create-github-app-token@bcd2ba49218906704ab6c1aa796996da409d3eb1 # v3.2.0
        id: app-token
        with:
          app-id: ${{{{ secrets.BONSAI_GITHUB_APP_ID }}}}
          private-key: ${{{{ secrets.BONSAI_GITHUB_APP_PRIVATE_KEY }}}}
      - name: Materialize candidate as data
        if: github.event_name == 'pull_request_target'
        env:
          PR_NUMBER: ${{{{ github.event.pull_request.number }}}}
          HEAD: ${{{{ github.event.pull_request.head.sha }}}}
        run: |
          git fetch --no-tags origin "refs/pull/$PR_NUMBER/head:refs/remotes/origin/pr-$PR_NUMBER"
          test "$(git rev-parse "origin/pr-$PR_NUMBER")" = "$HEAD"
          git worktree add --detach "$RUNNER_TEMP/candidate" "$HEAD"
      - name: Build trusted Bonsai
        run: |
          source="$(sed -nE 's/^bonsai_source = "([^"]+)"$/\1/p' bonsai.toml)"
          revision="$(sed -nE 's/^bonsai_revision = "([0-9a-f]{{40}})"$/\1/p' bonsai.toml)"
          test "$source" = "{source}" && test -n "$revision"
          git clone --filter=blob:none https://github.com/Quitetall/bonsai.git "$RUNNER_TEMP/bonsai"
          git -C "$RUNNER_TEMP/bonsai" checkout --detach "$revision"
          cd "$RUNNER_TEMP/bonsai"
          cargo build --locked --release
      - name: Check GitHub and candidate policy
        env:
          BONSAI_GITHUB_TOKEN: ${{{{ steps.app-token.outputs.token }}}}
        run: |
          candidate="$RUNNER_TEMP/candidate"
          if [ ! -d "$candidate" ]; then candidate="$GITHUB_WORKSPACE"; fi
          "$RUNNER_TEMP/bonsai/target/release/bonsai" github check --root "$candidate" --policy-root "$GITHUB_WORKSPACE" --format json
"#,
        source = CANONICAL_SOURCE
    )
}

fn pr_template(policy: &GithubPolicy) -> String {
    let warrant = if policy.profile == Profile::GovernedV1 {
        "\nWarrant: OW-WAR-####\n"
    } else {
        ""
    };
    format!("## Bonsai compliance\n\n- [ ] `bonsai check` passes.\n- [ ] GitHub policy files remain managed by `{}`.\n{}", policy.profile.as_str(), warrant)
}
fn dependabot() -> String {
    "version: 2\nupdates:\n  - package-ecosystem: cargo\n    directory: /\n    schedule:\n      interval: weekly\n  - package-ecosystem: github-actions\n    directory: /\n    schedule:\n      interval: weekly\n".into()
}
fn security() -> String {
    "# Security policy\n\nReport vulnerabilities privately to repository maintainers. Do not disclose exploitable details in public issues before remediation.\n".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn policy() -> GithubPolicy {
        GithubPolicy::standard("example/widget".into())
    }

    #[test]
    fn codeowners_file_exists_only_with_explicit_owners() {
        assert!(!managed_files(&policy()).contains_key(Path::new(".github/CODEOWNERS")));
        let mut with = policy();
        with.codeowners = vec!["@a/b".into(), "@c".into()];
        assert_eq!(
            managed_files(&with)[Path::new(".github/CODEOWNERS")],
            "* @a/b @c\n"
        );
    }

    #[test]
    fn governed_profile_adds_the_warrant_prompt() {
        let mut governed = policy();
        governed.profile = Profile::GovernedV1;
        let path = Path::new(".github/pull_request_template.md");
        assert!(managed_files(&governed)[path].contains("Warrant: OW-WAR-####"));
        assert!(!managed_files(&policy())[path].contains("Warrant"));
    }

    #[test]
    fn init_writes_files_then_validates_clean_and_detects_drift() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("bonsai.toml"), "[bonsai]\nversion = 1\n").unwrap();
        let created = init(dir.path(), &policy()).unwrap();
        assert_eq!(created.len(), 4);
        assert!(validate_managed_files(dir.path(), &policy()).is_empty());
        std::fs::write(dir.path().join("SECURITY.md"), "edited\n").unwrap();
        assert_eq!(
            validate_managed_files(dir.path(), &policy()),
            ["github-managed-file:SECURITY.md"]
        );
        // A second init refuses: the policy table now exists.
        assert!(init(dir.path(), &policy())
            .unwrap_err()
            .to_string()
            .contains("already exists"));
    }

    #[test]
    fn init_refuses_to_overwrite_a_human_owned_file() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("bonsai.toml"), "[bonsai]\nversion = 1\n").unwrap();
        std::fs::write(dir.path().join("SECURITY.md"), "mine\n").unwrap();
        let err = init(dir.path(), &policy()).unwrap_err().to_string();
        assert!(err.contains("refusing to overwrite"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("SECURITY.md")).unwrap(),
            "mine\n"
        );
    }

    #[test]
    fn policy_change_in_candidate_is_not_trusted_by_base_workflow() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("bonsai.toml"), "[github]\nprofile = \"standard-v1\"\nrepository = \"attacker/repo\"\nbonsai_source = \"github:Quitetall/bonsai\"\nbonsai_revision = \"97c29b5a1994a727ed566b556c26165b3f80c11d\"\n").unwrap();
        assert_eq!(
            candidate_policy_drift(dir.path(), &policy()).as_deref(),
            Some("github-policy-drift")
        );
        std::fs::write(dir.path().join("bonsai.toml"), policy_block(&policy())).unwrap();
        assert_eq!(candidate_policy_drift(dir.path(), &policy()), None);
    }

    #[test]
    fn workflow_pins_the_canonical_source() {
        let body = &managed_files(&policy())[Path::new(".github/workflows/bonsai-compliance.yml")];
        assert!(body.contains(&format!("test \"$source\" = \"{CANONICAL_SOURCE}\"")));
    }
}

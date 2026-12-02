# Bonsai for agents

How to put a repository's architecture in front of coding agents at no token cost when the
code is clean. The reasoning is in [ROADMAP.md](../ROADMAP.md#principles-owner-decisions-2026-12-02).

## 1. Block only what must never drift

Every rule is opt-in. A profile that blocks dependency direction, cycles and contracts, and
only advises on placement, size and leanness:

```toml
[rules]
layers = ["core", "domain", "app"]   # dependencies must point down this list
forbid_cycles = true                 # a cycle fails the gate
enforce_placement = false            # a misplaced file is reported, not blocked
max_files_per_dir = 0                # no size ceiling
allow = ["leanness-ratchet"]         # report a ratchet regression, do not block on it

[[contract]]
# what code under a path must do, must not do, and must keep
```

Locked blueprints (`bonsai blueprint lock`) always block: changing a locked shape is a
deliberate, reviewed act. Drop `leanness-ratchet` from `allow` when the ratchet should block.

## 2. Only the owner changes the rules

Agents may propose changes to the architecture; they may not approve them. In
`.github/CODEOWNERS`:

```text
/bonsai.toml        @owner
/bonsai.lean.json   @owner
/.bonsai/           @owner
/architecture/      @owner
```

With branch protection requiring code-owner review, a pull request that loosens a rule waits
for the owner even when every check passes.

## 3. A silent gate

`bonsai check --quiet` prints nothing on a pass, warnings included, and only the violations
(on stderr) on a failure. The exit codes are unchanged: 0 pass, 1 violation, 2 Bonsai could
not run.

**Pre-commit hook.** `bonsai hook install` adds `bonsai check --staged --quiet` to the git
pre-commit hook, composed into any existing hook. An agent that commits sees nothing unless
the commit is refused.

**Claude Code.** A `PostToolUse` hook checks after every edit. Claude Code shows a hook's
stderr to the agent when the hook exits 2, so the hook maps a violation to 2. In
`.claude/settings.json`:

```json
{
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Edit|Write|MultiEdit",
        "hooks": [
          {
            "type": "command",
            "command": "bonsai check --since HEAD --quiet --root \"$CLAUDE_PROJECT_DIR\" || exit 2",
            "timeout": 30
          }
        ]
      }
    ]
  }
}
```

`--since HEAD` keeps file findings to what the agent changed; repository-wide rules still run.
It judges tracked files, so a brand-new file is judged once it is staged, by the pre-commit
hook at the latest.

## 4. Let agents ask instead of read

After writing a file, an agent can run `bonsai place <path>`: a few lines ending in a verdict,
either "already in its coupled home" or the directory it belongs in. No agent needs to read
`bonsai.toml`. In 1.0, `place` judges files that exist; advice for a file not yet written is
planned for 1.1.

## Token cost

| Setup | Cost to the agent |
|---|---|
| CI or the pre-commit hook only | 0; failures reach a person or CI |
| `--quiet` hooks (above) | 0 on a pass; a few lines per violation |
| `bonsai place` after writing a file | a few lines |
| `bonsai conform` (planned, 1.3) | 0 for placement drift, repaired without the agent |

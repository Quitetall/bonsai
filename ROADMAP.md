# Roadmap

## Goal

You declare a codebase's architecture in `bonsai.toml` and blueprints. Bonsai enforces it on
every commit, and when the code drifts it moves the code back into shape without breaking the
build. It is meant for repositories where many people and agents write code: the architecture
is a rail they cannot cross, and the tool they use to restructure.

Bonsai is **feature complete** when, for Rust, Python, TypeScript and C/C++:

1. every signal is measured on every package (`coverage-unmeasured` reports nothing);
2. move, rename, split and extract are verified and roll back on failure;
3. `bonsai conform` repairs the violations a tool can safely repair;
4. the same findings reach CI, the editor and agents.

## Principles (owner decisions, 2026-12-02)

- **Block only what must never drift.** Dependency direction, layering, cycles, contracts and
  locked blueprints fail the gate. Placement, size, health and the leanness signals advise.
  A wrong rule that blocks makes agents bend the code around it (re-export shims, dumping code
  into whichever module is allowed, copying instead of depending), which is worse than the
  drift it prevents.
- **The rules change only by the owner's decision.** An agent may propose a change to
  `bonsai.toml` or a blueprint, and the owner approves it (CODEOWNERS on those files). A gate
  the gated party can edit is not a gate.
- **Agents never read the architecture.** The gate teaches by rejecting a change, and
  `bonsai place` answers "where does this go" in a few lines. Nobody loads a 4,000-line
  `bonsai.toml` into a context window.
- **Silent on a pass.** A clean change costs nothing to read; a violation costs a few lines that
  name the rule and the file.
- **Fail closed, never fake.** A signal that cannot be measured is reported as unmeasured, a
  failed verify rolls back, and a git failure fails the scoped check.

How to set this up: [docs/AGENTS.md](docs/AGENTS.md).

## Releases

| Release | Theme | Scope | Done when |
|---|---|---|---|
| **1.0** | Shipped and adopted | Binaries for Linux (x86_64, aarch64 musl), macOS arm64 and Windows; crates.io trusted publishing; build attestation, `cargo auditable`, CycloneDX SBOM. Consumers move to 1.0: LamQuant, OpenWarrant, Katana, BLUT. `check --quiet` and the agent setup. | `gh attestation verify` passes; `cargo install bonsai-arch` works on a clean machine; every consumer's CI runs the 1.0 binary. |
| **1.1** | Every signal measured | ~~Delete `legacy/`.~~ Done. Dead-code precision: Python `__all__`, TypeScript package exports, SCIP coverage for every package. C/C++ preprocessing driven by `compile_commands.json`. | `coverage-unmeasured` is empty on the four consumer repositories; dead code reports a confirmed true positive on a real repository, not only a planted one. |
| **1.2** | Refactoring beyond moves | Rename a symbol, split a module, extract a module into a new crate or package; C/C++ include rewriting. All through the same transaction: language server first, Bonsai's rewriter as fallback, verify, roll back. | Each operation has a plant-and-verify test, including a planted hidden reference that must roll back to an identical tree. |
| **1.3** | `bonsai conform` | Given the violations, plan the moves and extractions that make `check` pass, apply them, verify, roll back on failure. Repairs placement and size; reports, never guesses at, a dependency that points the wrong way, which is a design problem. | On a repository with planted placement drift, `conform` restores a passing `check` with no human edit, and the build still passes. |
| **1.4** | Where people and agents work | Diagnostics in the editor through an LSP server mode; an MCP server so agents query the fact graph and request moves; impact comments on pull requests through `bonsai-github`. | The same finding appears identically in CI, the editor and an agent session. |
| **1.5** | Architecture over time | Blueprint and rule drift history; findings that cite the ADR or Warrant behind the rule (OpenWarrant integration); trend reports. | A rule's finding links to its decision record, and a repository's history shows when each boundary was introduced and changed. |

## Not planned

- Automatic repair of dependency direction. The tool reports it with the offending edge; a
  person or agent decides the design.
- Network access in the analysis crates. GitHub support stays in `bonsai-github`.
- Changing rule ids, the JSON report, or exit codes within a major version.

## Known limits of 1.0

- Dead code is deliberately cautious: anything uncertain is treated as used. With every
  package indexed it reports 2 items on BLUT, both confirmed unused, and 228 on LamQuant, of
  which a 30-item sample was all unused (many are generated weight constants and register
  maps); the public API of published crates is never reported.
- About 22% of files in macro-heavy C/C++ (llama.cpp) parse with errors (22.73% of 1188 files
  before the conditional pass, 22.47% after it with the repository's own `compile_commands.json`).
  Provably dead `#if` branches are blanked, but the errors are mostly unexpanded macros
  (`"%" PRId64`, `GGML_API` export markers), not the branches of platform conditionals. They are
  reported and their items recovered where possible.
- `check --since HEAD` judges tracked files only; a new file counts once it is staged.

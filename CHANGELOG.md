# Changelog

All notable changes to Bonsai. Format loosely follows [Keep a Changelog]; versions are
[SemVer](https://semver.org). Dates are ISO-8601.

## [Unreleased]

## [1.1.0] — 2026-12-05

### Added

- `bonsai index --generate` also indexes Python projects (scip-python) and TypeScript packages
  with a tsconfig/jsconfig (scip-typescript), writing `python-<dir>.scip` and
  `typescript-<dir>.scip` next to the Rust indexes, so their dead code is measured instead of
  `coverage-unmeasured`. The indexers come from `PATH`, else pinned releases through `npx`
  (scip-python 0.6.8, scip-typescript 0.6.2). One that cannot run, or runs past 30 minutes, is
  reported on one line and skipped; Bonsai never fakes coverage. `--lang rust,python,typescript`
  selects languages; `--jobs` now bounds indexers across all of them.
- C/C++: a conditional-directive pass blanks `#if` branches it can prove inactive before
  parsing. Conditions are evaluated three-valued (a name that is not known is unknown, never
  0) from the file's `-D` flags, its own `#define`/`#undef`, and, for files built by a
  `compile_commands.json` entry, the platform implied by the compiler and `--target`
  (Linux, Apple, Windows). Line numbers do not move; unbalanced directives fall back to the raw
  text. On llama.cpp this lowers files with parse errors only from 22.73% to 22.47%.
- `bonsai index --generate` retries two indexer failures in a narrower form. scip-python can
  overflow its stack while analysing installed third-party packages (seen on numpy and scipy
  users); the project is indexed again without its Python environment, so its own code is
  measured and references into packages are not. A TypeScript project whose `tsconfig.json`
  `extends` a generated config (SvelteKit's `$app/tsconfig` before `svelte-kit sync`) is indexed
  again through a copy of its tsconfig without `extends`. A failing indexer's message now ends
  with the last lines of its own output. On LamQuant this takes coverage from 12 of 18 indexes
  to all 18, and 90 of 90 packages measured.
- `bonsai index --generate` indexes a JavaScript package with no tsconfig or jsconfig, from its
  `package.json` directory with an inferred config, and skips a package with no source file
  (which scip-typescript fails on). On Katana this takes coverage from 10 of 11 packages to 11
  of 11.

### Fixed

- Rust dead code: rust-analyzer records no reference for many names used inside macro
  arguments (`stream! { … }`, `view! { … }`) and attribute arguments
  (`#[arg(value_parser = parse_duration)]`, `#[error("{}", f(..))]`), so those items were
  reported dead. Every identifier inside a token tree now counts as a use by name. On BLUT this
  takes dead code from 9 findings (7 false) to the 2 real ones.
- `bonsai index --generate` with a relative `--root` (the default `.`) passed scip-python and
  scip-typescript a relative output path while running them inside the package directory, so
  every package outside the repository root failed to index; and the stale-index cleanup then
  compared those absolute paths with its own relative ones and deleted the fresh index. Output
  paths are now absolute and cleanup compares file names.
- Dead code never reported anything in a scip-python index: scip-python leaves
  `display_name` empty, so no symbol matched its definition. Names now come from the symbol's
  last descriptor when the index gives none.
- Python and TypeScript references outside every enclosing range (module-level code, or an
  indexer that records none) were dropped, which would mark a function called at import as
  dead. They are kept (`SemanticIndex::loose_refs`): inside a function or method they count for
  it; anywhere else (an assignment, a class body) they run at import and count as a use.
- A public method of a class in a private Python module is a root again, as its class may be
  reached any way at all.
- Dead code reported the members of `#[pymethods]` (and other attribute-registered) `impl`
  blocks, which Python calls; the `serialize`/`deserialize` functions of a module named by
  `#[serde(with = "…")]`; and Python names used only through an untyped receiver
  (`dataset._fetch_window()`), `super()`, or an import scip-python cannot resolve (a module on a
  modified `sys.path`). All now count as used. On LamQuant this takes dead code from 290
  findings to 228; a 30-item sample of the rest was all unused code.

### Changed

- Dead code for Python: a module with a private segment in its dotted path (`pkg/_impl.py`,
  `pkg/_x/y.py`) is no longer public API. Its public names count as used only when another
  module imports them by name or with `*`; otherwise they must be reached like any other item.
- Dead code for TypeScript: in an npm package that declares entry points, only the files
  those entry points reach through `export … from` are public API. Exports of other files must
  be reached. Packages with no declared entry point or a wildcard subpath keep every export.

### Removed

- The pre-1.0 `legacy/` crate and the `bonsai-legacy` binary.

## [1.0.0] — 2026-12-04

The first stable release. Rule ids, the `check --format json` schema and the exit codes
are now under semver. Same analysis as rc.4.

### Added
- Release binaries for Linux x86_64 and aarch64 (static musl), macOS arm64 and Windows
  x86_64, beside the existing Linux x86_64 glibc build. Each is built with
  `cargo auditable`, ships a CycloneDX SBOM, and carries build-provenance and SBOM
  attestations (`gh attestation verify`).
- Stable tags publish the crates to crates.io through trusted publishing once it is enabled
  for the repository.

### Fixed
- The refactor verifier builds on Windows: process groups are Unix-only, and a timed-out or
  aborted verify command there ends its process tree with `taskkill /T`.

## [1.0.0-rc.4] — 2026-12-04

Same code as rc.3, whose release build never ran: its gate picked up the runner image's
TypeScript 7 `tsc`. CI and the release gate now install the pinned TypeScript tools.

## [1.0.0-rc.3] — 2026-12-03

### Added
- `bonsai place <path> --draft <file|->`: where a file that does not exist yet belongs,
  judged by what its intended contents import (Rust, Python, TypeScript and JavaScript). Prints whether the path
  fits or which directory of the same package holds more of what it uses.
- `bonsai index --generate` indexes every Cargo workspace in the repository, not only the
  root one: `rust-analyzer scip` per workspace (`--jobs`, default 2), written to
  `.bonsai/indexes/rust-<dir>.scip`. Indexes of nested workspaces are rebased onto the
  repository root when loaded (`metadata.project_root`), so their files count as covered.
- `dead-code` judges the public API of `publish = false` crates by use once every Rust
  package is indexed: nothing outside the repository can use it, so a `pub` item nothing in
  the repository reaches is reported, with its own message. While any Rust package is
  unindexed, that API stays a root.
- TypeScript and JavaScript moves (`.ts .tsx .mts .cts .js .jsx .mjs .cjs`) in `bonsai move`,
  `place` (with `--draft`) and `tidy`, through the same transaction as Rust and Python. Every
  relative specifier naming the moved file is respelled in its own style (static and type-only
  imports, side-effect imports, `export … from`, `import()`, `require()`, `jest.mock`/`vi.mock`
  and other module-path calls, `declare module`, `/// <reference path>`), as are the moved
  file's own; a `paths` alias or `baseUrl` specifier is respelled when the same alias reaches the
  new place. The whole repository's imports are re-resolved as they would be after the move
  before anything is written. New refusals: `ExtensionChange`, `DestinationIndex` (and moving an
  `index` file), `EntryPoint` (a `package.json` names the file), `UnrewritableReference` (a
  package self-reference, a `#` import, an exact alias, an importer in another package, a plain
  string naming the file), `ResolutionChange` (the destination would capture another import),
  and `NoVerifier`. `typescript-language-server` is asked first (`[refactor] lsp.typescript`)
  and its edit must pass the same resolution check. Default verify: `tsc --noEmit -p <tsconfig>`
  (`tsc` from `node_modules/.bin` or `PATH`), else `node --check` on changed JavaScript; with
  neither the move is refused.

### Fixed
- `dead-code` treated public methods and constants of a type re-exported from a private
  module (`mod model; pub use model::Realm;`) as unreachable; they are public API.

## [1.0.0-rc.2] — 2026-12-03

The second release candidate of the 1.0 CLI (`crates/bonsai-arch`). 1.0.0-rc.1 (2026-12-02)
switched the `bonsai` binary to it; the pre-1.0 binary is `bonsai-legacy` until 1.1.

### Added
- `bonsai check --quiet`: prints nothing on a pass and only the violations on a failure;
  exit codes unchanged.
- `ROADMAP.md` (1.0 to 1.5) and `docs/AGENTS.md`, the setup for gating coding agents.

### Changed
- `bonsai hook install` writes `bonsai check --staged --quiet`, so a clean commit prints
  nothing. A hook installed by an earlier version is still recognised and removed.
- `bonsai check` captures blueprint witness output: a passing witness prints nothing, and
  a failing one carries the last 20 lines of its output in its `blueprint-contract`
  finding. `bonsai blueprint verify` still streams it to stderr.

## [0.3.0] — 2026-12-02

The last release of the pre-1.0 implementation, now kept in `legacy/` while the 1.0 crates
(`bonsai-arch-*`) are built beside it. Output of `check` and `lean` is unchanged.

### Changed
- **Workspace layout**: the crate moved to `legacy/` (package `bonsai-legacy`, unpublished);
  `cargo build --release` at the root still produces `target/release/bonsai`. Install with
  `cargo install --path legacy`.
- **`bonsai docs` needs a `[docs] compose` command**: the LamQuant-specific built-in composer
  (`docs/compose.py`) is gone.
- **Prebuilt binary**: tagged versions publish `bonsai-<tag>-x86_64-unknown-linux-gnu.tar.gz`
  with its `.sha256`.

### Security
- Dependencies updated past open RustSec advisories, including the bundled SQLite
  (RUSTSEC-2026-0459, via rusqlite 0.41) and rustls.

### Fixed
- The JSON report's key order (`tool`, `version`, `findings`) is now declared rather than
  inherited from a dependency feature that the update dropped.

### Known defects (fixed in 1.0)
- `check --since` drops `contract-seal` findings.
- Blueprint witness output is printed into `check --format json` output.
- `lean --save` deletes `_note` keys from `bonsai.lean.json`.

## [0.2.0] — 2026-12-02

### Added — GitHub compliance
- **GitHub compliance profiles**: `bonsai github init/check/plan/apply/doctor` establish and
  verify `standard-v1`: protected default branch, one review, strict Bonsai check, no bypass,
  deletion/force-push protection, SHA-pinned Actions, Dependabot, secret scanning, and push
  protection. Local `bonsai check` remains offline.
- **Trusted-base workflow template**: generated `pull_request_target` workflow builds public
  Bonsai at a full pinned SHA, materializes pull-request content only as data, and fails closed on
  missing GitHub App observation. GitHub mutation remains explicit `apply --confirm`.

### Added — repository digital twin and executable architecture
- **Declarative blueprints** for slots, typed ports, flows, invariants, implementations, variants,
  direct compatibility adapters, fusion policy, and executable witnesses.
- **Shape locks and semantic diffs** with content-stable BLAKE3 identities. Implementation changes
  remain within one identity; topology/schema/invariant changes require a new identity.
- **Transitive evolution checks** that resolve `supersedes` identities and require every historical
  permanent-port contract to remain represented with an executable native or direct-adapter path
  in the new shape.
- **Typed contract scaffolding** for Rust, Python, C, and TypeScript, including schema constants,
  input/output envelopes, implementation signatures, and contract-test surfaces. Generation is
  non-overwriting.
- **Automatic admission-gate integration**: `bonsai check` discovers root and `.bonsai/blueprints/`
  contracts, validates them, fails on missing or drifting locks, and reruns the exact witness
  contract pinned into lock schema v2.
- **Immutable typed fact snapshots** in bundled SQLite, source provenance, mutable refs over
  immutable history, bounded BQL dependency/impact traversal, and a read-only GraphQL projection.
- **Repository authority discovery** for conventional blueprint and SCIP paths, enabling harnesses
  to rebuild `main` before agent queries while leaving historical snapshots immutable.
- **Fail-closed SCIP freshness** for current snapshots when tracked sources are newer than a
  discovered compiler index.
- **Katana integration** through brokered MCP tools, replay-recorded results, a native deterministic
  Bonsai oracle, and optional data-only impact/shape-safe workflows.
- **LamQuant production proof** locking the existing LML lossless pipeline and its typed-chain,
  independent reference-DAG, and firmware/desktop byte-equality witnesses.

### Changed
- The framework is now Apache-2.0 licensed to support broad adoption across infrastructure,
  production, and meta-repository ecosystems.

### Added — polyglot duplication
- **Python function-clone detection** — the clone fold now spans `.rs` (brace-matched) *and*
  `.py` (indentation-based `def`/`async def` blocks); `Workspace::from_dir_ext` reads both. Excludes
  `def test_*` (pytest cases duplicate legitimately). Extends the "duplicated" pillar to LamQuant's
  Python half; dogfood surfaces 509 clone groups across the codebase.

### Deferred
- Move-engine SCIP-precision (nested `use crate::{…}` groups, `super::`/`self::`) is intentionally
  NOT done via source-grep — it would risk corrupting code in a tool that promises "reference-safe."
  It needs the SCIP symbol resolver (tracked deferred item in ADR 0134); the current resolver stays
  correct-for-the-idiomatic-case and honestly warns on what it can't prove.

### Added — duplication, deeper
- **Function-level clone detection** (`clones.rs`, surfaced by `lean`): extracts each function
  body (brace-matched, string/comment-safe), normalizes away comments/whitespace, and groups
  byte-identical normalized bodies across files — the copy-pasted-function (Type-1/2) clones that
  file-level dup misses. Excludes the signature (so renamed clones still match), trivial bodies
  (min-lines threshold), and `#[cfg(test)]` regions. New `clone-function` rule. Dogfood: 129
  clone groups surfaced on LamQuant.

### Added — ergonomics
- **Diff-scoped checking** — `bonsai check --staged` (index vs HEAD) / `--since <ref>` scope
  file-level findings to the changed files, so the pre-commit hook judges *the addition* rather
  than pre-existing debt in untouched files. Repo-wide gates (leanness ratchet, tree invariants,
  abstraction bounds) always apply. The installed hook now uses `--staged`.

### Added — false-positive reduction (trust)
- **Inline `// bonsai:allow` suppression** — the line-level FP valve: a finding is waived when its
  own line or the line above carries `// bonsai:allow` (any rule), `// bonsai:allow(dead-code)`
  (one rule / a `foo-*` family), or `// bonsai:allow(a, b)` (a set). `check` reports how many were
  waived (never silent). Lets a dev clear a genuine false positive at the source instead of
  fighting the gate.
- **Cross-file contract anchors** — a triggered file satisfies its `must_impl` anchor when the
  `impl` lives in *any* file under the level's path (against a `pub` type the file defines), not
  only the same file — eliminating the most common contract false positive.

### Added — nothing forgotten
- **Forgotten-code fold** (`forgotten.rs`, surfaced by `lean`): **unwired modules** — a `.rs`
  under `src/` that no `mod` declaration includes, so it isn't even compiled (the purest
  "forgotten"); and **undocumented public API** — module-level `pub` items with no doc comment.
  Source-based (works without a SCIP index), advisory (warning/info). Conservative: crate roots,
  aggregators, and cargo-discovered trees (bin/examples/benches/tests) are never flagged, and a
  module is only "unwired" when its name appears in no `mod` declaration at all.

### Added — structural health
- **Dependency-cycle detection** (`CodeGraph::dependency_cycles`, iterative Tarjan SCC over the
  real `file_deps` graph): mutually-entangled module groups — the canonical structural-inefficiency
  smell — are reported by `lean` (warning) and gated by `check` when `[rules] forbid_cycles = true`.
  Monorepo-safe (no recursion). New `structure-cycle` rule.

### Added — governed growth
- **Placement oracle** (`bonsai place <file>`): ranks the directories a file couples to and names
  its home — exact SCIP coupling for an indexed file, `crate::`-import scan for a new one; prints
  the reference-safe move when it's misplaced.
- **Conformance rules** (`[rules]`): `layers` (downward-only dependency direction), `max_files_per_dir`
  (bounded growth), `enforce_placement` (a misplaced file fails the gate). Opt-in per repo.
- **Architecture contracts** (`[[contract]]`): per-level fitness functions — *grow-through-anchor-traits*
  (`when_defines` → `must_impl`), *forbidden reach* (`forbid`), and *sealed seams* (`sealed`: an
  abstraction that may be extended with new impls but never replaced). Enforced fail-closed by `check`.
- **Automatic pre-commit gate** (`bonsai hook install`): writes a git hook that runs `bonsai check`
  on every commit, so a non-conformant addition is blocked with zero friction. `status` / `uninstall`
  included; resolves the hooks dir via `git rev-parse` (submodule/worktree-safe).

## [0.1.0] — 2026-07-19

First tagged release: the proof-of-concept hardened into a tool that runs from a laptop repo to a
monorepo.

### Added
- **Parallel content-scan substrate** (`scan.rs`): one gitignore-respecting walk, then a
  `rayon`-parallel read computing a stable **blake3** (256-bit) content hash, text/binary
  classification, line count, and on-demand near-dup shingles — replacing three serial re-reads and
  a non-stable 64-bit hash. ~204k files/s, ~437 MiB/s on a 200k-file synthetic tree.
- **Incremental scan cache** (`cache.rs`): `(size, mtime)`-keyed, atomic write, fail-safe (a stale
  cache can only cost a re-read, never a wrong answer). `.bonsai/scan-cache.json`, `--no-cache` opts
  out.
- **Uniform finding model** (`finding.rs`) with **text / JSON / SARIF 2.1.0** renderers and a rule
  catalog. `bonsai lean --format {text,json,sarif}` and `bonsai check --format …` for CI code
  scanning + a fail-closed exit code.
- **Multi-language SCIP merge**: `bonsai` discovers and merges every `*.scip` at the root, so a
  polyglot monorepo becomes one graph. Dead-code detection is conservatively Rust-only; the file DAG
  and misplacement span all languages.
- **Sub-repo detection**: nested repos/submodules are boundaries; cross-repo mirrors are
  informational, not counted as duplication.
- **Edge-case battery** (`tests/edge_cases.rs`) + **large-repo benchmark** (`tests/scale.rs`).

### Fixed
- **`apply` is byte-exact**: preserves each line's exact terminator (CRLF / LF / none) and the
  no-trailing-newline property; validates edits up front (a stale plan aborts with no partial write
  instead of panicking); writes atomically (temp + rename). Previously `lines().join("\n")` silently
  corrupted CRLF files.
- **Symlinks** are no longer followed (no phantom duplicate of a symlink's target, no cycle risk).
- **`dead_symbols`** no longer panics when a symbol's source file is missing/unreadable.

### Notes
- Deferred (design record in ADR 0134): a SCIP-precise move resolver (glob/re-export), a Rust-native
  docs fold, wiki/C4 export.

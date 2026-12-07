# Maintaining Bonsai

How to keep Bonsai working without the people who built it. What Bonsai is for, and what
comes next, is in [ROADMAP.md](ROADMAP.md). How to cut a release is in
[RELEASING.md](RELEASING.md).

## The rules that keep it trustworthy

- **Fail closed, never fake.** A package Bonsai cannot measure is reported as
  `coverage-unmeasured`. Never make a signal look clean by skipping it.
- **Uncertain means used.** Dead code treats anything it cannot prove unused as used. A false
  positive costs more than a missed finding, because people stop reading the report.
- **The contracts are semver.** Rule ids, the `check --format json` layout and the exit codes
  (0 clean, 1 an error finding, 2 Bonsai itself failed: bad input, config or I/O) change only in a major release.
  `tests/compat` pins them; if a compat test fails, the change is wrong, not the test.
- **No network in the analysis crates.** Only `bonsai-github` talks to GitHub. `cargo deny`
  enforces it.

## Layout

| Crate | What it owns |
|---|---|
| `bonsai-arch-core` | Ids, spans, findings, the rule registry, JSON/SARIF/text output |
| `bonsai-arch-config` | `bonsai.toml`, `bonsai.lean.json`, blueprints and locks, loaded losslessly |
| `bonsai-arch-lang` | tree-sitter adapters (Rust, Python, TypeScript, C/C++) and package discovery |
| `bonsai-arch-scip` | Reads SCIP indexes into one `SemanticIndex` |
| `bonsai-arch-model` | `RepoModel`, coverage, dead code (`dead.rs`), FFI stitch |
| `bonsai-arch-rules` | Every rule, leanness score and ratchet |
| `bonsai-arch-engine` | One analysis pipeline; `check` and `lean` are views over it |
| `bonsai-arch-facts` | The SQLite fact graph, BQL, GraphQL |
| `bonsai-arch-blueprint` | Shapes, digests, witnesses, scaffolds |
| `bonsai-arch-refactor` | `move`/`tidy`/`place` over language servers, with verify and rollback |
| `bonsai-arch` | The `bonsai` CLI (`src/cmd/*`), including `index --generate` |
| `bonsai-github` | The separate `bonsai-github` binary |

All crates share one version. Internal dependencies are pinned with `=X.Y.Z`.

## Day to day

```sh
cargo fmt --all
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked --release && ./target/release/bonsai check   # dogfood, as CI does
```

CI (`.github/workflows/ci.yml`) runs exactly these, plus `cargo deny` and the refactor tests
with a real rust-analyzer. `main` is protected: open a pull request, wait for green, bring
the branch up to date (`gh pr update-branch`) if asked, and merge with a merge commit.

## Indexes and coverage

Dead code and placement need SCIP indexes. `bonsai index --generate` writes one per Cargo
workspace, Python project and TypeScript package into `.bonsai/indexes/`:

| Language | Indexer | Where it comes from |
|---|---|---|
| Rust | `rust-analyzer scip` | `PATH` (rustup component) |
| Python | scip-python 0.6.8 | `PATH`, else `npx` |
| TypeScript/JavaScript | scip-typescript 0.6.2 | `PATH`, else `npx` |

The pinned versions are `SCIP_PYTHON_VERSION` and `SCIP_TYPESCRIPT_VERSION` in
`crates/bonsai-arch/src/cmd/index_gen.rs`. Two failures are retried in a narrower form there:
scip-python crashing on installed packages (retried with no Python environment), and a
tsconfig that `extends` a generated file (retried without the `extends`). When an indexer
fails, its last error lines are printed; start there.

After changing indexing or dead code, re-measure a real repository, not only the tests:

```sh
bonsai index --generate --root <repo>
bonsai lean --root <repo>        # "coverage: measured N/M packages", "dead code: K"
```

Measured at 1.1.0: LamQuant 90/90 packages and 228 dead items, Katana 11/11 and 0, BLUT
13/13 and 2. Spot-check findings with a text search before trusting a new count. A new false
positive usually means a kind of use SCIP does not record (macro arguments, PyO3 methods,
serde `with` modules, Python attribute access on untyped values); the fix goes in `is_root`
in `crates/bonsai-arch-model/src/dead.rs`, with a test beside the existing ones.

## Consumers

| Repository | How it uses Bonsai | Where the version is pinned |
|---|---|---|
| LamQuant | CI and the pre-commit hook run `bonsai check` | `tools/tool-versions.toml` (release URL and sha256) |
| BLUT | CI job `bonsai` runs `bonsai check` | `.github/workflows/ci.yml`, `BONSAI_VERSION` and `BONSAI_SHA256` |
| Katana | MCP tools `bonsai.*` and the `bonsai-architecture` oracle shell out to `bonsai` | None; `src/bonsai.rs` refuses anything older than 1.0.0 |

OpenWarrant is no longer a consumer. Its compat tests stay, because the JSON contract they
pin is the same one everyone reads.

After a release, moving a consumer to it is a pull request in that repository that changes the
version and sha256 (from the release's `.sha256` asset) and passes that repository's own CI.
A consumer that is not moved keeps working on its pinned release.

## Open items

- crates.io trusted publishing is not configured, so releases publish with a token
  (RELEASING.md, step 4). Configuring it is a crates.io setting per crate.
- About 22% of files in macro-heavy C/C++ parse with errors; the cause is unexpanded macros.
  See "Known limits" in ROADMAP.md.
- The katana `tui` timeline test `one_unbroken_line_beyond_u16_wraps_reaches_its_tail` failed
  once in CI and passed on rerun; it is Katana's, not Bonsai's.

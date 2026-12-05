# Compatibility harness

These tests pin the behaviour other projects depend on, by running a built `bonsai` binary
against small git repositories.

| File | Consumer | What it pins |
|---|---|---|
| `tests/openwarrant.rs` | OpenWarrant `war bonsai check` | `--version` format; `check --format json` layout, finding shape (its `valid_finding`), rule ids, exit 1 exactly on an error finding, `--since` scoping |
| `tests/katana.rs` | Katana `bonsai.rs`, `oracle.rs` | Its exact command strings: graph refresh with a fresh SCIP index, BQL `IMPACT`/`DEPENDENCIES`, `check --root .` |
| `tests/port_commands.rs` | the 1.0 CLI | `init`, `tree`, `stat`, `docs`, `ffi`, `index`, `hook`, `diff`, `apply` on small fixtures: exit codes, key output lines and the files written (`BONSAI_NEXT_BIN` selects the binary) |
| `tests/lamquant.rs` | LamQuant CI and pre-commit hook | Its `bonsai.toml` shape, `bonsai.lean.json` with `_note` keys, a locked blueprint (lock schema 2) |

## Running

```sh
cargo test --workspace                       # judges the workspace `bonsai`
BONSAI_BIN=path/to/bonsai cargo test -p bonsai-compat
```

A few tests pin defects found in the 2026-12-02 evaluation of the pre-1.0 implementation
(numbered as in that evaluation); they assert the fix:

| Test | Defect pinned |
|---|---|
| `seal_breach_survives_since_scoping` | #17: `--since` dropped `contract-seal` |
| `forbidden_cycle_is_reported_as_conformance_cycle` | cycles were emitted as `structure-cycle`, so OpenWarrant's `conformance-cycle` never fired |
| `witness_output_stays_out_of_the_json_report` | #16: witness stdout landed in the JSON report |

`blueprint-contract`, the one OpenWarrant id with no planted case here, is registered in the
1.0 rule registry and emitted for failing witnesses and broken bindings.

## Fixtures

`fixtures/layered` is a two-module crate whose `core` calls up into `app`, with a committed
`index.scip` from `rust-analyzer scip .`. Regenerate the index after editing its sources.

`tests/port_commands.rs` runs the binary named by `BONSAI_NEXT_BIN` (default `bonsai`);
`BONSAI_BIN` does not affect it.

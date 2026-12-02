# Compatibility harness

These tests pin the behaviour other projects depend on, by running a built `bonsai` binary
against small git repositories. The 1.0 CLI takes over the `bonsai` binary only when this
harness passes against it.

| File | Consumer | What it pins |
|---|---|---|
| `tests/openwarrant.rs` | OpenWarrant `war bonsai check` | `--version` format; `check --format json` layout, finding shape (its `valid_finding`), rule ids, exit 1 exactly on an error finding, `--since` scoping |
| `tests/katana.rs` | Katana `bonsai.rs`, `oracle.rs` | Its exact command strings: graph refresh with a fresh SCIP index, BQL `IMPACT`/`DEPENDENCIES`, `check --root .` |
| `tests/port_commands.rs` | the 1.0 CLI against legacy | `init`, `tree`, `stat`, `docs`, `ffi`, `index`, `hook`, `diff`, `apply` run through legacy and `bonsai-next` on the same fixtures: identical stdout and exit code (`BONSAI_NEXT_BIN` selects the 1.0 binary) |
| `tests/lamquant.rs` | LamQuant CI and pre-commit hook | Its `bonsai.toml` shape, `bonsai.lean.json` with `_note` keys, a locked blueprint (lock schema 2) |

## Running

```sh
cargo test --workspace                       # judges the 1.0 `bonsai`
BONSAI_BIN=target/debug/bonsai-legacy BONSAI_COMPAT_TARGET=legacy cargo test -p bonsai-compat
```

`BONSAI_COMPAT_TARGET` names the implementation under test. A few tests pin a known legacy
defect (numbered as in the 2026-12-02 evaluation): on `legacy` they assert the defect still
exists, so the test proves it is real; on `next` they assert the fix.

| Test | Legacy defect |
|---|---|
| `seal_breach_survives_since_scoping` | #17: `--since` drops `contract-seal` |
| `forbidden_cycle_is_reported_as_conformance_cycle` | cycles are emitted as `structure-cycle`, so OpenWarrant's `conformance-cycle` never fires |
| `witness_output_stays_out_of_the_json_report` | #16: witness stdout lands in the JSON report |

`blueprint-contract`, the one OpenWarrant id with no planted case here, is registered in the
1.0 rule registry and emitted for failing witnesses and broken bindings.

## Fixtures

`fixtures/layered` is a two-module crate whose `core` calls up into `app`, with a committed
`index.scip` from `rust-analyzer scip .`. Regenerate the index after editing its sources.

`tests/port_commands.rs` always compares the legacy binary (`BONSAI_LEGACY_BIN`, default the
workspace `bonsai-legacy`) with the 1.0 CLI (`BONSAI_NEXT_BIN`, default `bonsai`); `BONSAI_BIN` does
not affect it.

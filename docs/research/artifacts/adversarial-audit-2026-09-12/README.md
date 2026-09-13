# Adversarial audit, 2026-09-12

An independent adversarial read of the uncommitted working tree and the commits
behind it, written as a set of handoff packets for the agent that will repair
them. The audit changed no code, no test and no gate. Every claim names the
command that produced it or the file and line that carries it.

The working tree is one agent's in-flight task (`target/wizards-os-task.md`,
base `d3176b5`), so most findings are unfinished work rather than regressions on
`main`. That distinction is recorded per finding and does not soften anything:
the tree cannot be committed in its current state.

## Packets

Read in this order. Each packet is self-contained and names its own acceptance.

| Packet | Severity | Subject |
| --- | --- | --- |
| [01-gate-failures.md](01-gate-failures.md) | Blocking | One failing metering test, and why exact-total metering tests are a silent trap |
| [02-evidence-integrity.md](02-evidence-integrity.md) | Blocking | A template token in published status, two empty evidence records, one gate no job runs |
| [03-accounting-vocabulary.md](03-accounting-vocabulary.md) | High | The same retirement operation implemented five times with different semantics |
| [04-salsa-ownership.md](04-salsa-ownership.md) | High | An unfiled ADR draft, and an implementation its own draft argues cannot work |
| [05-module-structure.md](05-module-structure.md) | Medium | A 3,689-line module and its duplicated helper families |
| [06-library-abort-surface.md](06-library-abort-surface.md) | Medium | Public functions that abort where the documented contract promises refusal |
| [07-fuzzing-readiness.md](07-fuzzing-readiness.md) | Medium | Seven fuzz targets seeded with under 100 bytes each |
| [08-lints-and-platform.md](08-lints-and-platform.md) | Low | Unreasoned suppressions and unsafe code no local gate compiles |
| [09-second-pass-code-review.md](09-second-pass-code-review.md) | High | A panic reachable from a `Drop` impl, five `unreachable!` calls on error paths, and the surfaces cleared |
| [10-remediation-checkpoint.md](10-remediation-checkpoint.md) | Disposition | Repairs applied to the audited tree and the evidence, module, fuzz, platform, and Salsa work that remains open |

## Method

Commands run, on Windows 11, `cargo` stable per `RUST_VERSION`:

```
cargo clippy --all-targets --message-format short
cargo test --workspace
cargo fmt --all -- --check
cargo fmt --manifest-path fuzz/Cargo.toml --all -- --check
```

As of 2026-09-12 12:28 MDT: both formatting gates pass, clippy passes with no
warnings, and `cargo test -p wizc --lib` has one failure. `fuzz/` was not
compiled locally, because AFL instrumentation is a Linux path that CI owns.

**The tree is live.** The task agent edited
`crates/wizc/src/check/determinism/` three times during this audit, and two test
failures and two clippy warnings found at 11:50 were fixed by 12:28. Gate results
in packet 01 are timestamped and should be re-run rather than trusted. Packets 02
through 08 were re-verified against the tree at 12:28 and all still hold; they
describe structure and documentation rather than in-flight code, so they are not
expected to move on their own.

Scope read: 254 modified files with 64,821 insertions and 18,171 deletions, plus
63 untracked files including `fuzz/`, three Python gates and
`crates/wizrt-target-witness/`.

A second pass ([packet 09](09-second-pass-code-review.md)) read the new modules
in full: `api/fix.rs`, `api/sarif.rs`, `check/output.rs`, `db/lifecycle.rs`,
`db/check_output.rs`, `project/discovery.rs`, `crates/wzi/src/compiler.rs`, the
LSP and MCP concurrency surfaces, the dependency change, the fuzz harness
helpers, and the five most recent commits. It found the `Drop` panic in F9.1 and
cleared the rest.

Still not read line by line for semantic correctness: the bulk of the modified
`crates/wizc/src` check and inference code, in particular
`check/world.rs` (+2,052), `check/exhaust.rs` (+1,746),
`check/transaction/retire.rs` (+1,631), `check/linear.rs` (+1,180),
`api/rename.rs` (+2,776) and `crates/wzi/src/lsp.rs` (+3,736) beyond its
concurrency surface. These were read against the `AGENTS.md` absolutes and at the
sites the failing gates pointed to. A reviewer with more time should start there,
and packet 03 is the lens to read them through, since the duplicated accounting
vocabulary is what those files are largely made of.

## Checked and found clean

Recording what survived the audit is part of the evidence trail. None of the
following needs work.

- **`--compiler-limits` is not inert configuration.** The flag is flattened into
  exactly the six commands `STATUS.md` and the CLI reference name: `Check`,
  `Fix`, `Serve`, `Lsp`, `Mcp` and `Fmt` (`crates/wzi/src/main.rs:179, 262, 341,
  346, 351, 360`). `CompilerLimits` carries `#[serde(default,
  deny_unknown_fields)]`; the parser rejects a non-object through a map visitor,
  rejects trailing data through `decoder.end()`, and calls `validate()` before
  the command begins. Duplicate keys are rejected by the derived `Deserialize`.
  The documented claim holds exactly, including the word "duplicate".
- **Locks cover state, not work.** `check/traits/tables.rs` was the likeliest
  violation of the standing rule. `Table::solve` runs outside the mutex, the lock
  wraps only map reads and the insert, and the lost-race branch in `publish`
  handles the window between the two. The poison policy is uniform in production
  code; the `PoisonError::into_inner` calls are inside `#[cfg(test)]`.
- **`crates/wizrt-target-witness/`** is a real 47-line adapter: `no_std`,
  `forbid(unsafe_code)`, allocating through `try_reserve` and mapping failure to
  a typed error. It is wired into the `x86_64-unknown-none` CI check.
- **The new unsafe FFI is sound** as far as this audit could establish. See
  packet 08 for the evidence and the one caveat.
- **The Python gates** use no `shell=True`, `os.system`, `eval` or `exec`, and
  carry 2,870 lines of tests against 4,506 lines of gate.
- **Generated output is not tracked.** `site/dist/` and the generated canonical
  research copies are ignored; only authored sources are tracked.
- **No `TODO`, `FIXME`, `HACK` or `unimplemented!` markers** were added anywhere
  in the change. The absence is real, not the result of renaming: the drift this
  audit found is structural, and packets 03 and 04 are where it lives.
- **Both formatting gates pass**, including the new `fuzz/` manifest.

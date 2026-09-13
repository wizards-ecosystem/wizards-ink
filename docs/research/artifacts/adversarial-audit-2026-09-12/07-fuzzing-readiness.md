# 07. Fuzzing readiness

Severity: medium. The harness is good. It is not yet seeded well enough for a
nightly run to mean what the records will say it means.

## The oracles are sound

This is worth stating plainly, because the finding below is about inputs and
should not be read as criticism of the targets.

- `formatter_idempotence` asserts that formatting is a fixed point and that
  formatted output stays formattable. That is the correct property, and it
  catches the class of bug that matters.
- `compiler_budgets` observes six phases (lex, parse, lower, analyze, check,
  format) and compares outcome and usage across profiles, distinguishing success,
  typed refusal and compiler error. It checks accounting determinism rather than
  merely absence of panics, which is a materially stronger property than most
  compiler fuzzers attempt.
- `backend_differential` drives a structured `generated_source` rather than raw
  bytes and bounds input at 4,096 bytes, so it spends its budget on programs
  instead of on rejected garbage.

Seven targets, deterministic corpus and regression replay, minimisation commands,
source-bound reports and scheduled CI jobs. The design is right.

## F7.1 The corpora are effectively empty

Every target starts from almost nothing:

| Target | Seeds | Total bytes |
| --- | --- | --- |
| `lexer` | 1 | 41 |
| `parser` | 1 | 41 |
| `formatter_idempotence` | 1 | 37 |
| `checker_rollback` | 3 | 129 |
| `bytecode_validator` | 1 | 99 |
| `backend_differential` | 1 | 24 |
| `compiler_budgets` | 2 | 75 |

The `regressions/` directories are all empty apart from `.gitkeep`, which is
correct for a harness that has found nothing yet.

Meanwhile the repository already holds **1,251 `.wzi` fixtures** under
`crates/wizc/tests/fixtures` and 13 programs in `examples/v0.1`.

AFL's coverage-guided search compounds from what it is given. Seeded with a
41-byte file, a night of `parser` fuzzing is spent rediscovering that a
declaration has a keyword and a name. It will not reach the checker, the
transaction rollback paths, the budget accounting or the backends within a
scheduled window. The targets that can find the most interesting bugs
(`checker_rollback`, `compiler_budgets`, `backend_differential`) are exactly the
ones that need to start from valid, varied programs, and they have 129, 75 and 24
bytes respectively.

### What to do

1. Seed each target from the existing fixtures, selecting the ones whose shape
   matches the target, then minimise with `afl-cmin` and reduce each case with
   `afl-tmin`. The corpus should be committed after minimisation, not before.
2. Re-run the nightly and record the result.
3. Until then, do not describe the seven jobs as qualification anywhere. That
   constraint is the subject of [packet 02](02-evidence-integrity.md), and the
   two findings should close together: seeding the corpus is what makes the
   record worth filling in.

Acceptance: every target's corpus is derived from the fixture set and minimised;
one nightly run has completed; the fuzzing record carries its real numbers.

## F7.2 No target can produce invalid UTF-8

`fuzz/src/lib.rs:49` builds every text input through
`String::from_utf8_lossy(...)`. Each target that uses `source()` (`lexer`,
`parser`, `formatter_idempotence`, `compiler_budgets`) therefore receives only
valid UTF-8, because the lossy conversion happens before the compiler is called.

The compiler's encoding-error handling is real code with its own behaviour: the
bounded source reader distinguishes a budget refusal from an encoding error, and
`crates/wzi/tests/cli.rs` carries a purpose-built fixture with invalid UTF-8
beyond a one-byte limit precisely to separate those two outcomes. That path is
covered by one hand-written fixture and by no fuzzing at all.

Either add a target that hands raw bytes to the bounded reader, or record that
encoding errors are covered by fixtures only. This is discussed further in
[packet 09](09-second-pass-code-review.md).

Acceptance: a raw-byte target exists, or the decision is recorded in the fuzzing
record.

## F7.3 Nightly cost, worth one look

`.github/workflows/ci.yml` runs `cargo install --locked --version 0.18.2
cargo-afl` in each of the seven matrix legs, with `cache-targets: false` on the
Rust cache. That is seven from-source builds of `cargo-afl` per nightly, before
any fuzzing happens, inside a 45-minute per-leg timeout.

This is not a correctness problem and may be a deliberate trade for cache
simplicity. It is flagged only because the budget it consumes comes out of the
fuzzing time, and fuzzing time is the scarce resource here. Building the tool
once in a setup job and sharing it, or caching the installed binary, buys back
real minutes per target per night.

Acceptance: none required. Decide and move on.

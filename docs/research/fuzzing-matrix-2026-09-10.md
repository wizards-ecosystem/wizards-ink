# Permanent fuzzing matrix

Implementation record for [G-025](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface),
written 2026-09-10. This is evidence, not law: the roadmap owns the gate and no milestone
is declared here.

## Implemented matrix

The independent `fuzz/` workspace contains seven ordinary stdin-to-exit binaries. AFL's
forkserver starts a fresh process for each input, so compiler caches, one-time runtime
initialization, and a previous input cannot change later coverage.

| Target | Checked property |
| --- | --- |
| `lexer` | Ordered UTF-8 token spans reconstruct the complete source |
| `parser` | Recovery reconstructs the token stream and every tree reference stays in bounds |
| `formatter_idempotence` | Successfully formatted source is a fixed point |
| `checker_rollback` | Refused, cancelled and discarded candidates leave the published session unchanged; a successful candidate agrees with a fresh session |
| `bytecode_validator` | Every decoded image validates, has one canonical encoding and decodes back to the same value |
| `backend_differential` | Byte-guided, well-typed, terminating programs produce identical stdout and panic text on the tree walker and VM |
| `compiler_budgets` | Boundary profiles produce identical typed outcomes, details and deterministic construction, retirement, answer and publication accounting across lexing, parsing, lowering, analysis, checking and formatting |

The backend target and differential suite now import one generator module rather than
maintaining two source grammars. During extraction, an unretained local comparison was
reported to generate the suite's 720-program population before and after the move, with
SHA-256 `99db86d7e255c33fd3e15de5ea6cc7f8f5bb50ad7a12d1d45b0839bc07945fd5`
for both byte streams. The pre-extraction source and byte-stream framing command were not
retained, so that digest is a historical migration note rather than reproducible current
evidence.

## Tracked seed corpus

The 2026-09-12 seed audit considered all 1,284 `.wzi` files under `examples/`,
`crates/wizc/tests/fixtures/`, and `fuzz/fixtures/`. It retained 41 seeds totaling 10,887
bytes, with one seed for each selected accepted, recovery, rollback, budget, backend, or
bytecode shape.

| Target | Seeds | Bytes | Selected shapes |
| --- | ---: | ---: | --- |
| `lexer` | 6 | 1,662 | Comment boundaries, declarations, string forms, triple strings, multibyte source, unknown tokens |
| `parser` | 6 | 2,252 | Collections, item recovery, patterns and guards, string recovery, token recovery, nested type forms |
| `formatter_idempotence` | 6 | 599 | Comment placement, postfix chains, loop layout, nested matches, triple strings, width-driven calls |
| `checker_rollback` | 6 | 1,471 | Pre-cancellation, zero and partial work refusal, diagnostic recovery, changed and unchanged success |
| `bytecode_validator` | 4 | 3,164 | Unit return, string output, calls with conditional control flow, complete portable scalar opcode coverage |
| `backend_differential` | 7 | 7 | Every top-level generated-statement arm, including both typed-print choice paths |
| `compiler_budgets` | 6 | 1,732 | Empty and valid maximum profiles, mixed structural limits, recovery, tight materialization, zero profile |

[`fuzz/corpus/inventory.json`](../../fuzz/corpus/inventory.json) records the input encoding,
origin, semantic shape, and SHA-256 digest of every seed. Manifest validation rejects an
unlisted or missing corpus file, changed bytes, or an encoding mismatch. Within each
target it also rejects repeated bytes or shapes and fewer than three shapes. The existing
runner then replays every validated seed twice through its matching AFL-built target.
Fuzz-workspace tests decode and canonically re-encode all four bytecode seeds and check the
exact backend selector, rollback header, and compiler-profile choices.

The compiler-budget target carries every phase result through observation and canonical
normal retirement before publication. Lex, parse, and lower retire their prepaid `Arc`
handles without adding usage. Analysis pre-admits and explicitly retires `ModuleData`.
Checking retains its admitted module collection through the query and detail calculation,
then retires the full vector, its elements, and the `Checked` graph with sticky cleanup
precedence. Formatting retires either its successful `String` or diagnostic vector. The
harness keeps its one prepared, metered answer alive through `try_publish` and drops it
afterward. The target uses no unmetered `format!` and does not allocate an analysis
diagnostic projection just to compute its detail. On the frozen 2026-09-12 bytes, three
retirement tests and four fuzz-workspace tests passed, strict all-target fuzz Clippy
passed, and the six tracked compiler-budget seeds completed two deterministic direct
replays each. These 12 direct replays are focused target evidence, not the final AFL
qualification.

As a local readiness check on 2026-09-12, the seven ordinary target binaries built and all
41 seeds completed one direct standard-input replay with status zero. This establishes
that the tracked encodings reached their then-current harnesses. The command output was
not retained, so this remains a historical local observation rather than checkpoint
evidence. It does not qualify AFL instrumentation, the runner's two-replay determinism
check, minimization, or a nightly soak. The Python runner suite passed all 27 tests on
Linux, including the retained-finding command boundary.

The lexer, parser, formatter, rollback, and phase-budget targets receive compiler source
as `&str`; their byte inputs use lossy UTF-8 conversion. Raw invalid UTF-8 belongs to the
project reader before those compiler phases. The project-reader unit fixture checks that
invalid UTF-8 remains a load error, while the CLI fixture checks that a one-byte source
limit wins before an invalid fourth byte and that the default limit reaches the encoding
error. Extending a compiler-phase harness with file loading would combine two failure
boundaries. The seven-target contract therefore retains the exact reader and CLI fixtures
instead of adding another target.

The corpus is manually selected and derived, not the output of `cargo afl cmin`. AFL++
`afl-cmin` keeps a coverage-preserving subset of its input, so its output is evidence to
review against the selected shapes, never an automatic replacement for a semantically
chosen seed. `cargo afl tmin` applies only to a retained crash, hang, or invariant failure.

## Reproduction and retention

[`scripts/fuzz_matrix.py`](../../scripts/fuzz_matrix.py) accepts only the fixed target
set and accepts an evidence-output directory only beneath `target/`. It requires
`cargo-afl` 0.18.2, records the AFL++
and Rust versions, hashes the relevant tracked and untracked source before and after the
run, builds offline with the independent lockfile, and fails if the source changes. Its
source identity includes `.gitignore`, which excludes the independent workspace's
`fuzz/target/` build output.

For every target the runner stages content-addressed copies of both `corpus/` and
`regressions/`, plus a separate corpus-only input for `cmin`. It replays each combined
input twice through the instrumented binary and compares exit status and output digest.
It then runs `cargo afl cmin` on the corpus-only copy, with the fuzz run's memory limit
and 30-second execution timeout, under the same controlled environment and process-group
ownership and a separate `--cmin-timeout-seconds` deadline (600 by default). Minimization
passes only when the command exits cleanly, its staged input keeps the same file digests,
and its output under `targets/<target>/minimized-corpus/` is a nonempty set of distinct
regular files whose digests all come from that input. The replay comes first because
`afl-cmin` drops a crashing input without failing. A failed minimization fails the target
before fuzzing. AFL runs with a fixed seed, sequential queue,
no memory limit, a 30-second per-execution timeout and a separate wall-clock deadline.
The runner admits only a small host-path environment plus its exact compiler and AFL
controls. Its pre-fetched Cargo home may supply dependency cache bytes, but configuration
there or in a checkout ancestor outside the source-bound repository is rejected. The
report binds repository-local `.cargo` files and records the effective policy before and
after execution. A passing target requires numeric AFL `run_time` evidence at least equal
to the requested duration. It also requires both AFL finding directories, zero numeric
`saved_crashes` and `saved_hangs` counters, and no retained finding. The runner records
Linux `/proc/sys/kernel/core_pattern` and refuses a userspace crash-handler pipe instead
of suppressing AFL's crash-detection setup check. Timeout and abnormal-exit handling own
the complete process group and record graceful cleanup separately from forced
termination. After a command's leader exits on its own, every command the runner owns
waits a fixed 0.25-second grace for the rest of its process group to exit. Each command
record's `process_group_drain` states the grace, whether members remained at leader exit,
whether they drained within the grace, and how long draining took, measured from when
the runner observed the leader's exit. A voluntary drain within the grace passes and stays
recorded. A member that remains after the grace is terminated, marks the command as
requiring process-group cleanup, and fails it; forced termination is recorded separately.
The grace exists because AFL++'s Python `afl-cmin` on Python 3.14 leaves its
`multiprocessing` forkserver helper in the group for 15 to 19 ms after exit in 12 local
runs, which failed the first 2026-09-13 qualification attempt. A bounded post-cleanup
drain fails an execution whose output pipe remains open, including a descendant that
started a separate session. Crashes and hangs make the
report fail and remain under the controlled output directory. Any spawned AFL process is
inspected before its command failure is finalized, preserving finding and `tmin` evidence
while keeping the command failure as the primary result.

The report stores executed replays as records containing arguments, working directory,
standard-input path, and the complete controlled environment. Each target's
`corpus_minimization` record holds the executed `cmin` arguments, working directory,
environment, exit status, log digest and timeout and cleanup evidence. It also holds the
input and output file counts, each file's SHA-256, and a digest over each listing. A
`tmin` suggestion appears only for each retained finding, with an explicit `not-run`
status and the fuzz run's memory and execution-time limits. Hang suggestions select AFL's
hang mode. Minimized corpus output stays under `target/` for review, and a minimized
failure enters `fuzz/regressions/<target>/` only after review and a deterministic rerun;
the runner never mutates tracked corpus.
[`fuzz/README.md`](../../fuzz/README.md) is the contributor runbook.

Linux boundary tests use a fake AFL driver to cover successful build/replay/minimize/fuzz,
a nonzero `cmin` exit, a `cmin` timeout with process-group cleanup, `cmin` output that is
not a subset of its input, a `cmin` run that changes its staged input, wrong-version
refusal, missing and short `run_time` evidence, finding-counter disagreement,
a nonzero AFL exit with retained findings or missing output, an abnormal child exit,
timeout cleanup of a descendant, a descendant that exits within the drain grace, one that
outlives it, one that ignores termination after it, an escaped descendant holding the
output pipe, source stability and preservation of tracked seeds.

## Final local qualification

From the repository root on Linux, with `cargo-afl` 0.18.2 installed under the controlled
tool directory, run:

```text
CARGO_HOME="$(pwd)/target/afl-tools" PATH="$(pwd)/target/afl-tools/bin:$PATH" CARGO_NET_OFFLINE=true python3 scripts/fuzz_matrix.py --output target/fuzz-matrix-final --seconds-per-target 1 --build-timeout-seconds 900 --replay-timeout-seconds 30 --fuzz-timeout-slack-seconds 45
```

The one-second duration qualifies orchestration, deterministic replay, target execution,
finding collection and evidence publication only when every target records numeric AFL
`run_time` of at least one second. It is not a soak-duration result.

This qualification has not yet run against a stable source revision. No report digest,
source manifest, toolchain identity, or per-target result is recorded until that run
finishes without changing its source tree.

## CI and evidence boundary

The scheduled and explicit-soak workflow runs one isolated job for every target and
uploads its report even after failure. Formatting, denied-warning Clippy, dependency
advisories and the closed license set also cover the independent workspace. The
`compiler_budgets` target supplies G-024's fuzz component; G-026 owns sanitizer evidence.

The source-bound local seven-target qualification will validate the complete orchestration
before relying on the scheduled duration. Its exact report will be retained under the
ignored `target/fuzz-matrix-final/` working directory. A local one-second run does not
stand in for a hosted nightly soak. G-025 remains open until every target has a retained
`cargo afl cmin` corpus-reduction run; every distinct crash, hang, or invariant failure is
reproduced deterministically, reduced with `cargo afl tmin`, and promoted to
`fuzz/regressions/<target>/`, or the qualification records that none occurred; the
complete source-bound local qualification passes; and the CI-equivalent jobs run at a
pinned revision before the owner declares the row held.

# Hardening pass, 2026-09-06

Lifecycle: implementation record.

A focused pass against five classes of accumulated architectural weakness: inert
configuration, locks held across externally controlled work, unmeasured long-lived state,
an unbounded drain at VM teardown, and a shipped surface that could grow a lock by
accident. It is evidence for what landed, not law; the ADRs and the spec remain law.

Scope note: the pass was commissioned with ten phases. Five of them landed and are
recorded here; the five that did not start are named at the end with the reason, so no
reader infers them from the ones that did.

## 1. The rules are written down

[AGENTS.md](../../AGENTS.md) gains four absolutes, so the repairs below cannot be undone
by a later change that never knew about them: no inert configuration, locks cover state
and not work, every new failure boundary is tested on its abnormal exit, and direct
functions before dependency abstraction.

The roadmap rows that own the work say so:
[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) now owns
retained-state boundedness across repeated operations, discarded candidates and
cancellation, and states the plateau as part of what holding means. G-081 owns the bounded
handle-based file surface and the large-file crucible. G-058 is new and owns `wzi test`
execution, branch and semantic failure-path coverage plus the fault matrix. G-070's
network share is admitted only after G-134, and G-090 depends on G-134, so the first
network service cannot mint a session token before `std.secrets` exists.

[ADR-0140](../decisions/0140-teardown-retires-through-bounded-synthetic-turns.md) is the
one new record: teardown retires through bounded synthetic turns.

## 2. `wzi.toml` is gone until something parses it

`wzi new` wrote a manifest with a package name and version. No parser, resolver or policy
read it; the generated `AGENTS.md` told agents to read it and to discuss a toolchain pin
that could not exist. That is configuration in name only, and an agent that follows the
instruction learns something false about the project.

`wzi new` now writes `src/main.wzi`, `tests/main_test.wzi`, `AGENTS.md` and `CLAUDE.md`,
and nothing else. The generated instructions tell an agent to resolve the toolchain from
`wzi --version`, use the matching machine-documentation index, run the formatter, the
warning-denied check and the tests, inspect `wzi capabilities` before execution, and stay
in scope.

The scaffold's identity, race and rollback behavior is unchanged. `Point::ManifestWritten`
became `Point::SourceWritten`, so the replaced-project-file race is now run against
`src/main.wzi`: the same race, against a file that still exists. `racing_scaffolds_publish_one_complete_project`
asserts the four members and asserts that `wzi.toml` does not exist.

Two other places wrote a manifest only because the scaffold implied one was required —
`crates/wizc/examples/scale_bench.rs` and `crates/wizc/tests/project.rs` — and no longer
do. The live docs that presented it as configuration were corrected: the spec's project
layout, the tooling table, the first-project page, the language skill, and the status
block in `STATUS.md`, `README.md` and the site copy.

The policy for its return is recorded on G-073: parser, strict schema validation that
rejects an unknown field, current consumers, tests and scaffold generation land in one
slice, because a manifest nothing parses is inert configuration.

## 3. Three locks stopped covering work

**The compiler stop signal.** `Signal::fire()` held the callback mutex while running the
callback, and the registration API carried a warning that the signal must not drop or
reenter its own registration. `Signal` now holds `{ callback, firing }` behind one mutex
with a condition variable: firing clones the callback out, marks the signal firing,
unlocks, runs the callback, then clears and notifies. A registration's `Drop` clears the
callback, waits for any callback in flight, and only then detaches itself if it is still
the registered signal, so a retired registration still cannot cancel a new operation.

A panicking callback used to poison the callback mutex, and the next `Drop` would then
panic inside a drop. The `Quiet` guard clears `firing` on unwind and recovers from
poisoning, so `a_panicking_callback_still_retires_its_registration` now passes where it
previously aborted. The other new cases are
`dropping_a_registration_waits_for_an_inflight_signal`,
`a_retired_signal_cannot_reach_the_next_operation` (64 rounds of the retirement/cancel
race) and `cancellation_callback_may_observe_stop_reason_without_deadlock`.

**Trait table solving.** `TableCache::solve()` held the memo mutex across a whole
world solve on a miss, so an unrelated cache hit waited behind it. A miss now solves
outside the lock and republishes under it: if another thread published the key first, the
loser's table is retired through `prepare_drop`, which keeps the accounting honest, and
every caller gets the one canonical `Arc`. Duplicate race-time computation is accepted;
a global mutex across a world solve is not. No promise or single-flight subsystem was
added: there is no evidence duplicate simultaneous computation matters.

The four new tests use a `Budget` implementation that blocks the first charge a
`Table::solve` makes for its own storage — the first charge `TableCache::solve` does not
make — so "slow" needs no production hook.
`unrelated_cache_hits_do_not_wait_for_a_slow_miss` and
`racing_publish_leaves_a_valid_canonical_entry` both deadlock against the previous code.

**LSP cancellation.** `Cancellations::observe` called `handle.cancel()` while holding the
LSP cancellation-state mutex, putting that mutex in front of the compiler's. It now
clones the handle, updates its bookkeeping, unlocks, and cancels. A handle names one
compiler operation, so a cancellation that loses the race with retirement reaches a
finished operation and never the next one;
`a_cancellation_racing_retirement_never_reaches_the_next_request` runs that race 256
times. Queued cancellation is unchanged.

## 4. Retained editor state was measured, and it plateaus

No leak was guessed at. `crates/wizc/tests/retention.rs` drives the public `Session` API
under a counting global allocator across six workloads and samples live bytes and the
session's retained owner counts at thirty-two intervals. The method, the rule and the
retained record are in [benchmarks/editor-retention](../../benchmarks/editor-retention/).

`Session::retained()` is the new internal probe: active and spare source inputs, program
inputs and spares, and trait-table entries. It is `#[doc(hidden)]`, following
`QueryCounters`, and exists because a retention failure has to name the owner that grew
rather than a total.

**Result: nothing grows.** Over 100,000 alternating edits, 100,000 prepared-and-discarded
candidates, 25,000 budget-refused edits, 25,000 withdrawn edits, 50,000 edits cycling
through 100 files, and 50,000 whole session lifecycles, every workload's retained floor
moves by 1,568 to 1,792 bytes in total, and the figure is the same at 25,000 operations
as at 100,000 — it is the benchmark's own sample vector, not the session. No owner
repair was needed, because the measurement found nothing to repair. No database
compaction was built, for the same reason.

Three things the measurement itself got wrong first, kept here because each is a way this
kind of benchmark lies:

- One of the eight source variants reproduced the file's existing text, so
  `prepare_edit` took the unchanged path. The budget-failure workload calibrated its
  refusal threshold against that no-op and refused at the first charge for 2,000
  iterations while appearing to work. Variants now start at a digit the file does not
  already have, and the workload takes 2.4 ms an operation instead of 9 µs.
- The withdrawal sweep was a spin count, which means one thing in a release build and
  another in a debug one; in debug every withdrawal landed before the work and the
  workload silently became "cancel, then do nothing". It is now a fraction of one
  measured edit, and the workload asserts that its sweep straddles the work.
- Retained bytes are bimodal, about 270 KiB apart, depending on whether the sampled
  iteration left a warm candidate behind. A midpoint-versus-end comparison reads that as
  growth, and the first full soak failed on exactly that. The rule compares floors: a
  leak raises the floor of the distribution and a warm candidate does not.

The service half — that a client's buffers and open programs return to nothing — is
`repeated_buffer_cycles_leave_no_program_or_buffer_behind` in `crates/wzi/src/queries.rs`,
because the shared service's buffer list is internal to the `wzi` binary.

## 5. Teardown has no unbounded drain left

Deferred retirement was budgeted on every scheduler turn and unbounded at exactly one
place: final VM teardown, which drained whatever survived in one step because no turn
remained to charge. `unbudgeted_drained` existed only to count it, which made the per-turn
bound a statement about execution rather than about the runtime.

Teardown now loops `drain_deferred(DEFERRED_DROP_BUDGET)` while
`heap::orphaned_deferred_remains()`, so it takes synthetic turns under the same bound
until the queue is empty. It still retires nothing while another machine on the thread
has tasks, so a machine leaving early cannot pay another program's bill mid-run.
`drain_orphaned_deferred` and `drain_deferred_chunks` are gone, and so is
`unbudgeted_drained`: with no unbudgeted path there is nothing for it to count, and a
counter that is always zero is a claim maintained by hand.

> **Correction, 2026-09-07:** "no unbudgeted path" was wrong for the values the machine
> itself holds at teardown. A module-level value dropped after the synthetic turns, with
> no heap task to defer to, and took the unbudgeted drain the removed counter would have
> counted; the review of 2026-09-07 (finding F06) caught the gap by reasoning, and
> reinstating the counter measured 176 values on a 1,200-element constant. The machine now
> tears down under a heap task of its own, `unbudgeted_drained` is back because the drain
> it counts still exists for values dropped with no heap task, and the VM cases in
> `crates/wizc/tests/memory.rs` assert it stays zero. The correction note in
> [ADR-0140](../decisions/0140-teardown-retires-through-bounded-synthetic-turns.md)
> states the bound's unit.

`teardown_retires_wide_and_deep_structures_through_bounded_turns` builds a wide forest of
deep chains with copy-on-write sharing in a task that is orphaned at shutdown, and
asserts the queue empties, that every retired value belongs to some bounded turn, that no
turn exceeds 256, and that allocations equal logical frees. The existing cancellation and
retirement cases keep the same bound.

## 6. The shipped surface cannot grow a lock by accident

`the_shipped_surface_exposes_no_shared_memory_primitive` reads the generated prelude
inventory and refuses any name that reads as a mutex, a read-write lock, an atomic, a
shared cell, a guard, a spin, a fence or a volatile. Ordinary concurrency is tasks,
values, moves and actors; direct shared memory is the expert library at M6
([ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)),
and the way it would arrive early is a helper added beside the collections, not a decision
anyone recorded. Nothing about M6's own requirements moved.

## What did not start

The commissioned pass also named four items that are not begun, and no part of this
record should be read as evidence for any of them:

- **`wzi test` execution and branch coverage** (G-058). The bytecode carries body ids,
  program counters and one span per opcode, so the shape is available; nothing is built.
- **Semantic failure-path coverage and the fault matrix** (G-058). Depends on the above.
- **`Bytes` and an owned bounded file resource** (G-049, G-081). `RuntimeDriver::fs_read_text()`
  still materializes a whole `String`, and there is no streaming alternative. The
  compiler's own source loader is separately fine: `crates/wizc/src/project/read.rs` is
  already chunked, cancellation-aware, bounded and fallible.
- **`Secret`, `std.secrets` and `std.crypto`** (G-134). Accepted in
  [ADR-0139](../decisions/0139-secrets-are-minted-under-their-own-effect.md) and unbuilt.
  The roadmap ordering added above is the guard that stops networking landing first; it is
  not an implementation.

## Gates run

`cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings` and
`cargo test --no-fail-fast` on Windows GNU. The soak was run from the release build of
`crates/wizc/tests/retention.rs` with `WIZZY_RETENTION_SOAK=1`. Hosted platform
qualification and macOS remain unexercised, as they were before this pass.

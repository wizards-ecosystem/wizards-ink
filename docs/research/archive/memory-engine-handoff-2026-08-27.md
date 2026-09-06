# Memory-engine handoff — 2026-08-28

> **Archived 2026-09-06.** A historical handoff, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

This is a tested pause point, not a completion claim. Packaging and the outer library
ring have not started. The committed Go comparison fails ADR-0010's v0.2 performance
gate, so work stops at that boundary.

## Held at this checkpoint

- WIR-M distinguishes duplicate, borrow, transfer, take, and explicit release. A
  backward CFG liveness pass rewrites last uses and places releases on the correct
  control-flow edges while preserving parameters, closure cells, writeback roots,
  borrowed owners, exceptional cleanup roots, and persistent REPL roots.
- `Heap<T>` uses an integrated raw non-atomic reference-count header. Literal strings
  use the immortal encoding; dynamic strings and aggregates are reclaimable. `Unit` is
  immediate rather than heap allocated.
- Guest activations own exact-type reuse pools. Green tasks own budgeted deferred-drop
  queues, drain at scheduler boundaries, and finish reclamation on cancellation or exit.
- Reclaimed heap blocks retain reusable aggregate payload storage. VM aggregate
  construction fills pooled vectors directly, and active-frame pools avoid a hash-table
  lookup on every allocation.
- VM slots represent integers, floats, booleans, and unit directly. Stable projection
  bases borrow instead of retaining, scalar definitions need no release, literal ranges
  use typed loop control, integer-literal arithmetic uses immediate operations, and
  root assignment no longer round-trips through an empty projection path.
- Runtime counters expose allocations, frees, reuse, retains, releases, COW clones,
  immortal hits, live and pooled peaks, and deferred-queue behavior without contaminating
  the timed benchmark run.
- `wzi explain-memory` describes the emitted ownership and runtime mechanisms rather than
  an unimplemented design.
- The committed benchmark corpus covers recursive allocation churn, unique and shared
  COW mutation, 100,000-task fan-out, a one-million-node drop, same-frame reuse, and
  list/map churn. Every Wizzy and Go checksum agrees.
- ADR-0086 now places a general Cranelift tier before packaging. The backend compiles
  complete scalar WIR-M bodies and resumable scalar cycles with exact Int, Float, Bool,
  Unit, overflow, source-site, stack-trace, and scheduler-fuel behavior. Native state
  survives task swaps and generic VM exits. Dynamically tagged scalar slots preserve
  mixed-register bodies without treating heap values as scalars. Heap-bearing operations
  still exit to the VM, so the benchmark hot loops are not yet fully native.

## Performance gate

The three-sample Windows comparison misses the 1.5× Go threshold on every row. Ratios
range from 26.215× for deep drop to 789.685× for unique COW mutation. The evidence is in
`benchmarks/memory/RESULTS.md`; the raw ignored artifact is
`target/memory-bench/windows-amd64.json`.

The published table is the reproducible baseline, not a claim about the final local
tuning. Subsequent diagnostic runs cut unique COW from about 309 ms to about 147 ms,
shared COW from about 155 ms to about 63–73 ms, and frame reuse from about 430–454 ms to
about 219–223 ms. Shared COW now enqueues no deferred work because immediate scalar
children do not consume the heap-object drop budget. These were adaptive single-run
measurements; rerun the committed three-sample harness before updating `RESULTS.md`.

The remaining miss is still decisive. Unique COW is allocation-free after setup yet is
roughly 379× its published Go median; frame reuse performs only three system allocations
for 1,000,002 logical allocations yet remains roughly 20.5× slower. This evidence rules
out allocator tuning, including a tracing-heap prototype, as the route to the 1.5× gate
for the allocation-free row. Bytecode dispatch and representation overhead now dominate.

## Verification at the pause point

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test --quiet`
- `cargo test --release --all-targets --quiet`
- `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --quiet`
- raw-header Miri tests with intentional immortal process-lifetime leaks ignored: five
  passed after the reusable-payload and active-frame-pool changes
- `cargo build --release -p wzi --target wasm32-wasip1`
- `git diff --check`
- committed Wizzy/Go benchmark harness: three samples and matching outputs

The format check, strict Clippy, and full debug test suite above were rerun successfully
after the last VM change on 2026-08-28. Release tests, docs, Wasm, diff checking, and the
three-sample benchmark are green from the preceding checkpoint but were not rerun after
the final safe VM specializations; rerun them before the next release claim.

The intentionally ignored differential soak had passed earlier in the tranche. Its final
rerun reported no failure but was stopped after roughly 150 seconds to make this handoff;
rerun it before claiming the next green release checkpoint.

At the final night checkpoint, `cargo check -p wizc --all-targets`, all six native unit
tests, and all eleven native/VM integration tests passed. Those integration tests cover
scalar calls, floats, traps, resumable loops, exact scheduler turns, pending failures,
cancellation, resume-time traps, and partial native regions across VM boundaries. Strict
Clippy passed before the final dynamic scalar-comparison change; it and the full debug,
release, documentation, Wasm, Miri, differential-soak, and benchmark gates must be rerun.

## Resume here

1. Add general native support for scalar-field struct construction and consuming
   projection. Keep the existing `Value::Struct`, `Heap`, WIR-M ownership operations, and
   runtime counters authoritative. A `NativeState` object arena plus imported runtime
   helpers is the intended boundary; do not silently scalar-replace aggregates in JIT IR.
2. Make `frame_reuse`'s loop a supported native cycle through that mechanism. Differentially
   assert output, traps, scheduler behavior, and every memory counter against the VM before
   measuring performance. Non-taking object copies and external heap imports may continue
   to exit generically until their RC behavior is implemented exactly.
3. Extend the same general lowering to lists, maps, task fan-out, and deep structural drops
   without recognizing benchmark bodies or adding benchmark-only operations. Every corpus
   row must execute its hot path natively before the performance gate can pass.
4. Rerun strict Clippy first, then the full debug, release, documentation, Wasm, Miri,
   diff, soak, and three-sample benchmark gates. Do not update `RESULTS.md` from a debug or
   single-sample diagnostic run.
5. Add Nim ARC/ORC, Swift ARC, shared-atomic stress, and executable Wasm comparison rows
   only after the primary Go gap is materially reduced.
6. Do not begin packaging or libraries until the gate is held or ADR-0010 is formally
   superseded.

`Shared<T>`, cross-thread delayed-free ownership, dead-object pointer reversal for
structural child storage, and explicit reset/reuse WIR-M operations remain future work;
do not describe this checkpoint as the finished memory engine.

## Files that lead back into the work

- `crates/wizc/src/vm/memory.rs` — CFG liveness, last-use rewrite, and release placement.
- `crates/wizc/src/vm/code.rs` — ownership-aware WIR-M operations.
- `crates/wizc/src/vm/exec.rs` — ownership-aware execution and scheduler integration.
- `crates/wizc/src/native.rs` — scalar Cranelift eligibility, lowering, traps, and the
  resumable-state boundary.
- `crates/wizc/src/interp/heap.rs` — raw header, counters, frame pools, and task queues.
- `crates/wizc/src/interp/value.rs` — iterative destruction and aggregate COW behavior.
- `crates/wizc/src/memory.rs` — observable memory decisions.
- `benchmarks/memory/README.md` and `benchmarks/memory/RESULTS.md` — reproduction and
  evidence.
- `docs/design/memory.md` and `docs/research/memory.md` §D — governing design and ordered
  checklist.

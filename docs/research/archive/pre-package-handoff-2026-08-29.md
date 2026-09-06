# Pre-package foundation handoff — 2026-08-29

> **Archived 2026-09-06.** A historical handoff, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

This checkpoint closes the work before capability values, packaging/self-packaging, and
the outer library ring. ADRs and normative design remain authoritative; this report
records the implementation and validation state at the boundary.

Evidence note: the benchmark's raw per-sample JSON, executable hashes, and exact Go
artifact were not retained. The ratios below are the checkpoint's historical report, not
an independently reproducible gate record. The runner now emits and requires a retained
schema-2 record for the gate rerun; the semantic validation described here is unaffected.

## Outcome

The semantic foundation is held, and the native performance implementation was complete at
this checkpoint. General Cranelift regions cover the
committed loop workloads, direct native calls cover recursive aggregate work, scheduler
fuel and traps remain VM-owned observations, and deep values fall back to VM frames once
the bounded native machine stack is exhausted. Native/VM differential fixtures cover
recursive aggregate construction and projection, suspension across recursive calls, and
safe machine-depth fallback with exact memory counters.

The benchmark runner now checks its own eligibility claim. Before warming or timing, a
general control-flow/call-graph verifier rejects any reachable loop containing a generic
VM operation and any recursive cycle without complete direct native lowering. Positive
and negative unit tests hold that verifier independently of the benchmark corpus.

## Performance evidence

The checkpoint reported that its final five-sample Windows comparison passed every 1.5× Go
row with matching checksums:

| Workload | Ratio to Go |
| --- | ---: |
| recursive allocation churn | 1.275× |
| unique COW mutation | 1.264× |
| shared COW mutation | 0.371× |
| 100k green-thread fan-out | 1.450× |
| one-million-node deep drop | 0.288× |
| same-frame reuse | 0.948× |
| list/map churn | 1.436× |

The transcribed medians, environment note, counters, and the missing-evidence limitation
are in the [historical benchmark summary](../../../benchmarks/memory/RESULTS.md).

## Validation

All of these completed successfully in an isolated `CARGO_TARGET_DIR`:

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test --all-targets`
- `cargo test --doc`
- `cargo test --release --all-targets`
- `cargo build --release`
- `cargo doc --workspace --no-deps`
- release-CLI warning checks and canonical-format checks over `examples/v0.1` and
  `examples/v0.2`
- the ignored release soak: 20,000 generated programs, including 10,569 trapping cases,
  agreed across both semantic backends and survived formatting
- the reported five-sample native/Go memory gate with native hot-path verification enabled;
  its raw record was not retained

No benchmark probe or validation process remains active; the benchmark runner keeps one
env-gated bytecode dump (`WIZZY_BENCH_DUMP`) that stays off unless set.

## Boundary

Two engine tranches precede that boundary: the performance gate rerun with a retained
schema-2 record, and cleanup-slot unification — the VM's `Op::Cleanup` reads the slots it
cleans while the interpreter's cleanup takes them, so the same checker tables run under
two ownership disciplines; the drop elaboration must become consuming on both backends
before further cleanup-touching work. After those, the next work is the v0.3
authority/package boundary: capability values, package manifests and approval flow,
self-packaging, WebAssembly/component output, and the outer library ring in their roadmap
order. None of that later surface is claimed by this checkpoint.

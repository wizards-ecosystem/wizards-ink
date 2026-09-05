# Bounded memory-pass relational oracle evidence

This component is organized at the preceding root checkpoint
7ae3565d3df32b781980f3793d98694a20127b96. Its tests actually ran in the isolated
493b1996913a2d3c964a425b8e915bf53c929bb1 checkout plus the exact five-file accepted
validator overlay identified in validator-overlay.json. The five-file accepted.patch
is based on that isolated checkout. These are not test results for an unmodified 7ae3565
checkout or for the later combined root integration.

The independent std-only reference interprets 24 valid acyclic single-frame WIR pairs
before and after the actual ownership pass. Returned deep values and ordered normal
close events each agree with expectations constructed before optimization. Coverage
includes seven transfer rewrites, stable versus replaced projection owners, and both
target-edge and fallthrough releases. The manually assembled bytecode is interpreted
only by the reference, never executed through VM/Value/Heap/native code. A separate
ordinary source fixture runs four Boolean/index inputs through the existing tree/VM
test helper, with independent literal output expectations and reclamation assertions.

The positive focused and full gates passed. The full gate ran cargo fmt --all,
cargo clippy --all-targets --locked -- -D warnings, and cargo test --locked:
1,513 passed, zero failed, three ignored. All five owned sources and 1,545 captured
compiler-input files remained unchanged before/after each test gate. Maps include all
tracked and nonignored untracked files under crates/ and .cargo/, plus Cargo.toml,
Cargo.lock and rust-toolchain.toml; external toolchain/dependency artifacts are not
content-attested. Focused and full observations are byte-identical.

After positive model review, a standalone scratch harness used an exact copy of the
frozen reference. The original snapshot anchor returns ([1,2], [9,2]); a copied stream
with its first Copy(1,0) replaced by Move(1,0) rejects the later read of the emptied
owner. The expectation and source identities were retained before compilation/execution.
The harness exits successfully because that rejection is expected. This is pure-model
sensitivity, not a production optimizer mutation or evidence from runtime RC execution.
The accepted five source files remained unchanged. The standalone executable is omitted;
its digest is retained in the original sensitivity validation record.

The root review record retains an independent static model/adapter/source review and
independent recomputation of all 24 expected values/close traces, plus readback of the
exact symbolic sensitivity distinction. Hashes bind these records and raw evidence;
they do not prove the truth of a recorded execution independently of its trusted capture.

## Scope

Construction, projection, mutation and returns contain Copy values only. Opaque resource
inputs move into whole local cleanup owners; close returns Unit. Resource-bearing
aggregates/Some and returned resources are excluded. Borrow validity is checked when
used; a dead borrowed slot may remain present. Empty Release is allowed. Internal
release timing and logical claim counts are not compared as guest observations.

Constructor windows are disjoint. Calls/writeback, cells/captures, escaping borrows,
REPL persistence, loops, partial moves, abnormal/failing/suspending cleanup, maps/slices,
scheduling/native behavior, physical refcounts, pooling/deferred destruction, performance
and platform closure remain outside the claim. Conservative all-true resource masks
are remapped metadata here; structural validation does not prove their semantic truth.
This is a finite translation-preservation slice, not a full-pass or Core proof. G-023
remains open beyond the bounded evidence.

## Preservation and verification

archive.json maps logical original files to deduplicated stored bytes, using deterministic
gzip where smaller. All raw logs, maps, scoped sources, observations and records are
preserved exactly. Initial format-01 snapshots are retained separately: formatting
changed source bytes and succeeded. There were no failed positive implementation tests.
positive-README.md is the original frozen positive-phase note written before sensitivity;
its pending-sensitivity wording is historical, not the final status of this archive.

Run `py -3 verify.py` (or `python3 verify.py`) from this directory. It verifies the exact
file inventory, stored/decoded hashes, source and compiler-map joins, command/log totals,
all 24 expected/observed value records, and sensitivity identities/distinction. It never
executes a retained script, compiler or guest program. `--extract NEW_DIRECTORY` recreates
the original logical file layout after verification; the destination must not exist.
Native binaries and full compiler source copies are intentionally absent.

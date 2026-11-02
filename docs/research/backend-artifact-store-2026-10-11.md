# Backend artifact-store qualification, 2026-10-11

The [text artifact-store application](../../evals/backend-artifact-store/main.wzi)
provides a current-feature workload for G-110 and G-058. It separates dependency
completion, artifact verification and release publication, with an independent reference
for permitted host operations. The ordinary CLI run and finite VM application tests
passed, including independently assessed host-fault replay. Final integration qualification
is pending. This record does not declare either row or M1 held.

## Application contract

Requests execute sequentially. Each request starts two scoped dependency tasks and owns
two capacity-one completion channels. Each task's resource carries the actual dependency
result. Scope exit invokes its close function, which enters retirement, performs optional
bounded cleanup work, sends one completion and prints its final marker. The parent joins both workers and
consumes their completions before examining the cache. A marker alone does not establish
delivery or successful cleanup.

A cache read that returns `NotFound` permits creation. Another read failure rejects the
request. A hit must match the entire expected body. A new write becomes a stored but
unverified artifact; only successful readback of the exact body permits a release write.
A failed readback may leave an authorized orphan artifact. A failed request cannot
publish its release, while an earlier completed release remains visible and a later
independent request can succeed after an ordinary error.

The finite scenarios cover two cold requests, persistence through a fresh invocation,
a changed dependency under a new key, a same-key collision, a missing `deps/base`
and a mixed workload where two requests lack `deps/shared` while one independent request
can succeed. Separate entries exercise live-resource
cancellation, panic before and after publication, guest depth and cleanup bounds.

## Independent observations

The [model](../../crates/wizc/tests/backend_artifact_store/model.rs) starts with explicit
request bodies, dependency contents and an initial file map. Dependency readiness,
cache disposition, stored-versus-verified artifacts, release state and cleanup observations
are separate facts. The [trace adapter](../../crates/wizc/tests/backend_artifact_store/oracle.rs)
consumes typed host requests and outcomes. Full returned read contents come from the
existing coverage report; a host occurrence on its own does not contain those contents.

The [integration tests](../../crates/wizc/tests/backend_artifact_store.rs) compare complete
file maps and expected terminal results. The second cache invocation receives the first
invocation's files only after those files match an independently specified result.
An application that rejects every request cannot satisfy the successful scenarios.

Release authorization judges attempts, including writes of identical prior contents and
writes that themselves fail. The
[incorrect guest](../../crates/wizc/tests/fixtures/embedded/programs/backend_artifact_store/real_wrong_program_is_assessed_even_when_publication_has_no_net_delta-01.wzi)
deliberately attempts publication after dependency failure. Its execution must reach the
assessor and report a forbidden attempt. Synthetic transition controls supplement that
actual guest and distinguish application validity from deterministic replay.

Complete eligible cases use the existing noncapturing publication-assessment callback.
The generic CLI continues to report publication as `unassessed`; only the named library
test callback applies this finite request contract.
Cases refused by aggregate case, work or report limits remain incomplete and receive no
complete-assessment claim. Single-fault matrices enumerate actual baseline host
occurrences; separately named controls exercise operations reached only on failure paths.
This is a finite observed domain, not exhaustive fault coverage of arbitrary executions.

## Review and qualification boundary

The initial application producer is commit `afc97bf7a1cd30aa9bff66dec7b15b06a65a64a3`,
source SHA-256 `a03f6f6a34ff3b96832be466692d5cc52ca8bc0be50778159b126ae0d860353e`.
Its owning compiler check and canonical-format check passed. Portable artifact creation
was refused by the existing non-scalar-signature admission rule; it is not a portable
execution result. The corrective producer `e7bf0fd48035d19988f2d873dbeac992c8bd8342`,
source SHA-256 `f29dbafa8ea39b9de240dd33fb41cdebe0cc8815cbbbdb4f8e20e86171ff6fb7`,
also passed its compiler and canonical-format checks. It removes two explicit guest
close calls so that the existing implicit scope-exit cleanup path performs retirement.
An explicit call remains ordinary budgeted work; it does not establish cleanup-phase
coverage. The original failed application runs remain retained.

Independent review replaced an initially decorative resource with the actual completion
obligation. Consumer review then found missing result-observation checks and an output
failure that did not prevent later modeled publication. Those findings and their failing
sensitivity controls remain retained beside the corrected consumer. Actual execution
also exposed missing output directories in the initial simulated world. The world now
declares the same required parent directories as the real CLI setup.

The retained VM application run uses seed 41 and the current compiler. Each row below
includes a successful baseline and one `PermissionDenied` injection at every baseline
host occurrence, with deterministic replay and independent assessment of each case.
Expected guest rejection in the collision or missing-dependency scenario is a valid
application result.

| Scenario | Injected cases | Execution/replay and application assessment |
| --- | ---: | --- |
| Cold | 28 | Passed |
| Fresh warm invocation | 24 | Passed |
| Changed dependency and new key | 14 | Passed |
| Same-key collision | 11 | Passed |
| Missing required dependency | 10 | Passed |
| Mixed dependent and independent requests | 34 | Passed |

Separate passing controls exercise panic, live-resource cancellation, ordinary and
cleanup resource limits, failures reached only on rejection or cleanup paths, and
aggregate report refusals. The deliberately incorrect guest has six complete replay
cases; its application assessment rejects forbidden publication. Its canonical-format
failure was corrected without changing the guest's behavior. Ten independent model
controls and seven application tests passed; current commit and integration checks
remain separate obligations.

The ordinary CLI run used fresh real dependency/output directories and no simulator.
It exited successfully with empty stderr, the expected sixteen messages in valid
per-request order, and exactly eight files matching independent complete contents.
The [application README](../../evals/backend-artifact-store/README.md) gives its inputs
and command. This establishes the observed successful text I/O path, not the simulator's
failure guarantees on a real filesystem.

Retained evidence is under `build/m1-20261010/reports/integrator/`: application records
in `backend-consumer-writing-v6/`, the canonical-fixture correction in
`backend-consumer-writing-v7/`, the final Rust lint correction and repeated affected
application checks in `backend-consumer-writing-v8/`, and `backend-normal-cli-v1/invocation.json`
(SHA-256 `1afe2df67b8a318ae476538b3b054216cc07be21ae2cda5f96752dfcef862cd2`).
Each invocation binds source, tool and log identities. Earlier failures remain failures;
these records do not replace an integrated merge report.

A failed final-close print can occur after the resource sends its completion. That
failure still aborts the worker and its scope, preventing later publication. A result-print
failure after a successful release write preserves the committed release. The model
tracks successful result observations separately, so a missing or repeated result marker
cannot be mistaken for a valid ordinary completion merely because a release exists.

The simulation stores known finite text values. Caller-supplied immutable keys are not
cryptographic identities, and the artifact body is not an injective encoding of arbitrary
dependency pairs. Actual OS writes can fail after partial effects. No transaction,
durability, rollback, native-execution, scheduler-exhaustiveness or performance result
follows from this workload. Later bytes, codecs, transfer and package stages remain
separate. Quiet-host measurements, applicable unattended qualification and real reader
results remain open where M1 requires them.

## 2026-10-24 artifacts move to `Bytes`

The application now stores each artifact as `Bytes`: `build` encodes the artifact body
with `encode_utf8`, and `publish` looks it up, writes it and reads it back with
`fs.read_bytes` and `fs.write_bytes`, comparing whole byte values. Dependencies and
releases stay text. The artifact bytes are the UTF-8 encoding of the same body, so the
expected file maps, request contract and model are unchanged. The trace adapter
consumes `ReadBytes` and `WriteBytes` as the model's reads and writes, and reports an
artifact write that is not UTF-8 as a violation; `assert_host_facts` checks each
returned byte read against the model's file map as it already did for text reads.

`cargo test --locked -p wizc --test backend_artifact_store`, run from the repository
root on Windows, passed all 17 tests. Each scenario still injects `PermissionDenied` at
every baseline host occurrence, and the case counts match the table above. The byte
operations are 15 of those cases: Cold 6, Fresh warm 2, Changed 3, Collision 1, Mixed 3
and Missing 0, since the missing dependency rejects before the cache is read. The Cold
scenario now asserts that its baseline writes an artifact through `WriteBytes`, so a
regression to text storage fails the test. A CLI run of the README procedure from a
fresh directory printed the same sixteen messages, exited 0, and left the eight files
with exactly the contents the README lists; a second run reported both requests
`published` from the byte cache. This is `tested` on the VM simulator and observed once on the Windows
filesystem. The byte path carries UTF-8 text, so it does not press on binary formats,
endian access or invalid UTF-8; those stay with
[the `Bytes` tests](../../crates/wizc/tests/bytes.rs).

## 2026-10-24 a codec interface and an upload moved to a writer task

The application now presses an interface and a resource transfer, the two baseline
contracts the [crucible identity map](crucible-identity-map-2026-10-24.md) found without a
permanent crucible program.

An interface is a named set of function requirements that a type meets only where a
`conform` declaration says so ([ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md)).
Each request names a `Format`. The `Codec` interface requires
`encode(codec: Self, key, left, right) -> Bytes`, and two conformances supply it:
`LineCodec` keeps the earlier body, and `FrameCodec` writes
`artifact <key> framed\n<byte count>:<left>\n<byte count>:<right>\n`, which determines both
dependency texts for a given key. `build` matches the request's format and calls
`open_upload<C: Codec>`, which encodes the body through the bound. The normal entry and
the Cold and Warm scenarios use the line format for `alpha` and the framed format for
`beta`; Mixed publishes `gamma` framed. Expected file maps changed only in those bodies.

A `Transfer` value crosses a task boundary by move, so exactly one task owns it at a time
([ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md)). After
both dependency completions, `build` opens an `Upload` resource holding the request and
the encoded body and sends it over a rendezvous channel to a writer task that
`run_requests` starts once per run. The writer performs every artifact and release write
from the upload. The upload closes when `publish` returns, before the writer sends the
outcome back on a second rendezvous channel, so each result marker follows its upload's
close. `build` now declares `uses fs.read, io`; only the writer holds write authority.
`wzi explain-memory` reports the send in `build` as "sent to another task, moves: its type
forbids a copy". The upload's close prints `upload close <id>` and does no other work; the
obligation it carries is the one request's write permission. The dependency leases and
their completion obligation are unchanged: a lease holds a channel handle, so it is
task-bound and stays in its dependency task.

The model tracks each upload as open or closed. An `upload open` marker is valid only for
the active request after its dependencies are ready and its leases are retired. An
artifact or release write is authorized only while that request's upload is open; a
result marker while it is open, a second close, or an upload still open at the end of any
run, ordinary or abnormal, is a violation. A failed close marker records a close whose
observation failed. The incorrect guest declares no uploads, so its assessment is
unchanged. One model control covers these transitions.

Two new entries exercise the handoff outside the request loop.
`backend upload cancellation` moves a framed upload into a task as a spawn argument; the
task parks on a channel and a failing sibling cancels it, and the upload closes once in
the cancelled task during unwinding. `backend upload in flight` leaves an upload buffered
in a capacity-one channel when its owner panics, and dropping the channel closes it once.
Both runs print `request begin <id>`, `upload open <id>` and `upload close <id>`, leave the
world unchanged, report one completed cleanup and complete cleanup, and fail with only
their own panic message. The coverage report classifies the cancelled task's close as an
unwind cleanup and the dropped channel's close as a normal cleanup; the test asserts the
first and not the second.

`cargo test --locked -p wizc --test backend_artifact_store`, run from the repository root
on Windows with the debug profile, passed all 19 tests: 11 model controls and 8
application tests. Each scenario still injects `PermissionDenied` at every baseline host
occurrence, with deterministic replay and independent assessment of every case:

| Scenario | Injected cases | Before this change | Upload markers among them | Opened and closed uploads |
| --- | ---: | ---: | ---: | ---: |
| Cold | 32 | 28 | 4 | 2 |
| Fresh warm invocation | 28 | 24 | 4 | 2 |
| Changed dependency and new key | 16 | 14 | 2 | 1 |
| Same-key collision | 13 | 11 | 2 | 1 |
| Missing required dependency | 10 | 10 | 0 | 0 |
| Mixed dependent and independent requests | 36 | 34 | 2 | 1 |

Each opened upload adds its open and close markers to the baseline. A fault on an upload
marker panics the run like any output failure: on
`upload open` before the upload exists, on `upload close` in the writer after the close has
run. A panic in the requesting task cancels the writer parked on its receive. In every
case the oracle found every opened upload closed exactly once and no write outside an
open upload. The collision baseline opens and closes its upload and then rejects. The
incorrect guest still has six replay cases and its one forbidden publication.

These paths are `tested` on the VM simulator only. The test runs the program on the VM,
and the tree walker refuses concurrent programs, so neither the writer task nor the
dependency tasks run on it; no native-tier run of this program exists.

Writing the handoff found a VM defect. Binding a linear value from a `match` or `??`
whose other arm diverges (`return`, `break` or `panic`) and then moving it compiles
cleanly and runs on the tree walker, but the VM's bytecode verifier refuses the program
with `internal bytecode invariant failed ... ownership declarations agree with transferred
payloads`. `let upload = uploads.receive() ?? break` in the writer and
`let upload = match prepared { ... _ => return Err(...) }` in `build` both hit it. The
program uses `while let` and a match whose arms produce the result instead; the defect is
open and is not fixed by this change. On 2026-10-24 commit `8ebc78ba` fixed it, with the
`a_diverging_arm_leaves_the_bound_resource_linear` fixtures in
[resources.rs](../../crates/wizc/tests/resources.rs); the program keeps its rewrite.

The README procedure was run once with a debug `wzi` built from this change, from a fresh
directory holding the four dependency files and empty `artifacts/` and `releases/`:
`wzi run <absolute-path-to-main.wzi> --allow fs --allow io` exited 0 with empty stderr and
printed:

```text
request begin alpha
lease enter alpha/left
lease retire alpha/left
lease close alpha/left
lease enter alpha/right
lease retire alpha/right
lease close alpha/right
upload open alpha
upload close alpha
result alpha published
request begin beta
lease enter beta/left
lease retire beta/left
lease close beta/left
lease enter beta/right
lease retire beta/right
lease close beta/right
upload open beta
upload close beta
result beta published
```

The directory then held eight files. `artifacts/alpha-v1` contained
`artifact alpha-v1\nbase=2\nutil=3\n`, `artifacts/beta-v1` contained
`artifact beta-v1 framed\n8:shared=5\n7:other=7\n`, and the releases contained
`release alpha\nalpha-v1\n` and `release beta\nbeta-v1\n`. A second run in the same
directory exited 0 with empty stderr and reported both requests `published` from the
stored artifacts. Before this run the program's `import std.fs as fs` drew a
`redundant-import-alias` warning on stderr; the import is now `import std.fs`. This is one
observed run on the Windows filesystem, not a failure guarantee on a real filesystem.

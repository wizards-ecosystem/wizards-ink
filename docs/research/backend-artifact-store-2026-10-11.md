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
[incorrect guest](../../crates/wizc/tests/fixtures/embedded/programs/backend_artifact_store/publication_after_failed_dependency.wzi)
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

# G-027 guest-depth runtime implementation, 2026-09-05

The runtime contract of [ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)
is implemented in the shared `codex/g027-runtime` worktree at base
`03bca09aee95b72016fd1c1475e0625a6cf99fe7`. This record describes uncommitted implementation
and passing controls, including the independent transition oracle, later call-ownership
repairs, combined Windows Rust gate, compatibility checks and fresh public CLI validation.
Hosted platform qualification and final integration remain open; G-027 and Foundation
are not declared held.

The [accepted law record](guest-depth-budget-2026-09-05.md) and its original fourteen-case
plan retain their law-checkpoint bytes and pending labels. This later implementation does
not rewrite their historical evidence, change the accepted contract or promote earlier
algorithm runs to the new runtime source.

## Implemented owners and public boundaries

`ExecutionOptions { max_call_depth }` validates to an immutable `ExecutionProfile`.
The default is 65,536 and this implementation accepts exactly 0 through 65,536. Unsupported
settings are typed configuration refusals before guest entry. Existing convenience APIs
choose the same default as an explicit profile. Compiler per-input work/byte budgets and
cancellation remain G-024; this runtime allowance does not bound total memory, tasks,
execution time or instructions.

Each task owns a branded admission counter. A successful semantic call receives a
non-clone permit that remains occupied through body execution, writeback and cleanup.
Refused calls retain transferred argument ownership for cleanup without acquiring or
retiring a permit. Implicit-close and compiler-synthetic entries are exempt; explicit
close and ordinary guest helpers still count. A child inherits the profile, starts its
own count and reserves its root before runnable publication. Save/install, parking and
backend transfer move existing ownership. Diagnostic ancestry does not consume child depth.

The shared abnormal carrier distinguishes panic, cancellation, termination and resource
limit. A guest-depth failure retains the limit, attempted count, task, source/host site
and callee identity. `RunOutcome` exposes typed failure and configuration fields;
`TestRun`, REPL and standalone native retain their existing typed boundaries. Human text
remains a projection, and the CLI's existing test JSON adapter uses the common typed
panic serialization. This is not a new universal outcome serializer or run JSON mode.

`wzi run`, `wzi test` and `wzi repl` accept `--max-call-depth N`. Validation happens before
guest loading/execution, and each selected test or REPL entry receives a fresh allowance.
The saved-local REPL rollback contract is preserved. Simulation and replay use the host
API: recordings bind the immutable profile before effects and decisions, and a replay
cannot substitute another limit or restamp an existing recording. No simulation/replay
CLI command is introduced. Detached `wizrt` reports a typed depth resource limit using
its existing body/PC identities and `usize` frame setter; image bytes and other quotas stay
within their existing contract.

## Native continuations and task cleanup

Compiled guest calls return requests to one heap-continuation driver shared by standalone
scalar and VM-hosted native execution. Arithmetic remains compiled. The driver keeps exact
caller/resume PCs, destinations, register windows and borrowed origins; nested permits
move with those windows. The enclosing VM frame or standalone wrapper keeps the root
permit. Summaries use the same admission and fuel boundary as ordinary calls.

Yield and handoff consume/export the actual active continuation. Resuming does not restart
the root, replay a call, reload closure captures or admit the same frame again. Native
spawn returns before child publication, and a reserved native child enters the same driver.
The old recursive machine guest-call path and its machine-depth guard are removed from
the implemented producer. Unsupported semantic operations retain explicit eligibility/fallback
boundaries; this does not claim complete native translation correctness.

Finite task controls exposed a cleanup-location defect while propagating a child's first
failure. The VM now retains the child's public typed cause and provenance while selecting
the parent's cleanup plan at the parent's current site. Child/sibling/root cleanup order,
pre-start cancellation and quiescence have scoped passing controls. A separate private
host-controlled writeback test checks that a failed delivery keeps the callee's permit
through argument/result cleanup; it makes no claim that a legal guest can bypass exclusivity.

Private call-boundary controls then exposed missing cleanup ownership before argument
transfer. The repaired checker/compiler retains the caller's evaluated owners in source
acquisition order until the atomic call transition takes the inout places. A refused or
not-yet-started callee retains its transferred parameter owners. Default expressions have
their own body and linearity plans; a failing default cleans partial expression owners,
completed defaults and then the caller's remaining owners without closing mirrored values
twice. Default constructors and arithmetic keep the existing constant-expression law.

Three repaired cancellation tests pass fifteen boundary observations: six scalar VM/native
paths, three resource VM paths and six named/reordered or partial-inout VM paths. These
private host-controlled checkpoints distinguish reverse source acquisition before transfer
from reverse parameter cleanup after transfer; they do not claim guest control of those
checkpoints. Three public default tests additionally pass nine tree/VM/native-enabled VM
paths for later-default arithmetic failure, partial constructor failure and successful
explicit override. Resource-bearing native-enabled execution retains its mixed-runtime
eligibility boundary. The initial cancellation failure remains retained as historical evidence.

Root's later static review found that host outcome/rendering inspected only immediate
suppressed failures. The corrected iterative descendant walk keeps a nested resource limit
visible beneath a later cleanup termination, upgrades primary exit zero when required and
preserves a nonzero primary exit. One focused test passes eight tree/VM observations at
limits 1 and 2. Existing immediate labels and typed suppression nesting remain unchanged.

Failure equality compares every public field and the complete ordered suppression tree.
Private unwind cursors belong to cleanup control and do not define diagnostic identity.
The iterative comparison preserves the existing tree/VM host-outcome contract. Native
arithmetic traps spill current register values and ownership tags before exporting the
continuation, so moved owners and updated scalars reach the VM at the exact trap PC.

## Scoped execution evidence

The development records below live under the feature worktree's `target/`. They retain
their individual commands, raw logs, source-map scopes and earlier failed attempts. They
are not a frozen whole-compiler gate, and later source observations are not retroactive
test-time attestations. Counts identify Rust tests, not independent acceptance cases;
filters and later refinements overlap and are not summed into a coverage percentage.

| Retained packet | Passing observation and boundary |
| --- | --- |
| `g027-tree-focused/tree-02`, `depth-01`, `failure-01`, `repl-01` | Eight tree controls, five production admission-owner tests, two typed projection tests and one REPL control. The owner tests are not the independent model. |
| `g027-runtime-diagnostics/vm-depth-03` | Ten finite VM controls; native-enabled paths apply where supported. Fuel yields, task cleanup and failed delivery have their stated private/public scopes. |
| `g027-runtime-diagnostics/vm-zero-05` | One refined zero-host test covers the required one-spawning-close case and two-spawn task-slot reuse across VM/native-enabled and production/simulation paths. It asserts exact spawn/thunk attribution, no runnable child, reverse cleanup and no scheduled decision. |
| `g027-native-controls/attempt-03` and five separately named regression filters | Eight native continuation controls and five existing single-test filters pass. The native-only source freeze is a later readback, not a whole-source attestation. |
| `g027-recording/attempt-01`, `child-attempt-01` | Nine runtime tests and two earlier replay filters pass. The later child test records/replays two profiles at two seeds and compares typed outcome, cleanup, effects and decisions exactly. |
| `g027-cli/attempt-01` | Five finite CLI tests pass with observed source/input identities. |
| `g027-wizrt/attempt-01` | Package formatting/Clippy, four depth tests and the existing fixed-size multi-budget test pass; this is a detached-package scope. |
| `g027-tree-focused/supplement-termination-finish.json` | Two tests pass fourteen tree/VM observations for termination precedence and exactly-once driver begin/finish across success, root refusal and configuration refusal. |
| `g027-nested-suppression-review/validation.json` | One later nested-cleanup test passes eight observations; the accompanying Wasm compiler Clippy check passes. This is neither a Wasm guest backend nor a full platform gate. |
| `g027-call-depth-oracle/attempt-01`, `attempt-02` | Three independent-reference tests pass first 84, then 193 scoped public paths; the fourteen-ID mapping and projection limits are below. |
| `g027-child-cleanup/attempt-01` | One case 10 companion test passes fourteen paths: ten guest executions and four changed-profile refusals across VM/native-enabled production and recording/replay. Its stability claim covers two owned source files. |
| `g027-artifact-depth/attempt-03` | One test passes twelve decoded/encoded compiler-produced scalar image observations, with typed body/PC attribution and exact output. Detached image execution remains separate from the ledger adapter. |
| `g027-case11-cancellation/repair-attempt-01` | Two call-plan metadata tests and three cancellation tests pass; the latter contain fifteen boundary observations. The packet's overall failure belongs to the separately corrected native ListPush test expectation. |
| `g027-case11-cancellation/repair-defaults-attempt-01` | Three public default tests pass nine backend observations; seven memory tests and seven structural-validator tests also pass. The packet's then-unresolved native-test label is historical. |
| `g027-native-atomic-push-review/correction-01` | One finite ListPush ownership/eligibility test passes after its new shared-host-list expectation was corrected to the existing pre-mutation fallback contract. Only native.rs stability is asserted; no production eligibility weakening or native capacity/performance claim. |
| `g027-fixture-policy-repair` | A fresh formatter processes 29 new complete fixtures and changes eight layouts; the REPL template and historical fixtures stay unchanged. Eighteen fixture-policy tests pass, including the resource-header diagnostic false-positive correction. Original bytes and the incremental patch are retained. |
| `g027-memory-report-repair/focused-01` | All fifteen existing memory integration tests pass after `explain-memory` reads inout transfers from the atomic call's writeback metadata. Original place spans, path hops and exact callee attribution are preserved. |
| `g027-failure-equality-repair/focused-01`, `g027-native-trap-export-repair` | Three failure identity/projection tests, nine unchanged termination tests, the new four-instruction native ownership control and the unchanged native trap integration regression pass. Private cleanup cursors are excluded from public equality; native trap export preserves current owned slots, scalar values and exact PC. |

The three stored-main REPL regressions retain their original guest programs and use an
explicit 4,000-call profile, preserving their historical workload under the new default.
They assert the typed resource limit and canonical header. The preparation and earlier
failed combined attempts remain in `g027-runtime-combined-03bca09`; they are not passing
whole-suite evidence.

The fourteen-row `g027-contract-reconciliation` packet records the earlier source/log
cutoff and its narrower coverage honestly. Its pending labels predate the later child
replay, zero-host attribution/reuse and termination supplements above; it remains intact.

## Actual portable-depth control

The dated positive run used a fixed 193-byte countdown fixture, SHA-256
`b8bd325c07ec8c78a73b4163ec6f855b30f72b4872007870f460fee03e057f49`, returning 7.
The current [canonical fixture](../../crates/wizc/tests/fixtures/embedded/programs/guest_depth_portable/positive-01.wzi)
is 158 bytes, SHA-256
`8d160ecee50011df5c9450845ac4782a1eeabecdd629910814ce6b26bc4e718c`; the later
formatter changed layout only. `g027-fixture-policy-repair` retains both byte identities.
The original execution record remains bound to the original bytes. Its main path has one
`main` plus countdown values 65,534 through zero:
`1 + 65,535 = 65,536` simultaneously active semantic calls. The standalone native entry
starts countdown directly at 65,535 and has the same 65,536 calls including its root.

The [integration test](../../crates/wizc/tests/call_depth_portable.rs) asserts the exact
successful result on tree, VM, VM-hosted native and standalone native, each with the default
and an explicit 65,536 profile: eight paths. It also requires the complete native countdown
path to be eligible. On the recorded Windows host, the one test passes on an ordinary
libtest thread, with no stack-size override. Its separately bounded build and execution
complete within 300 and 120 seconds respectively; no deadline was increased.

`g027-portable-depth/result.json` binds the executable
`15bdbe3eccc13e82a50853c180f1f528543037da847b0c7cb9c6a8c0e45427e4`
and 1,581 compiler inputs, aggregate
`c527aecc0ee7f109ce72214938b31b5e4057cfca3fdc8a054e95038f8db08eea`, stable before/after
that build and execution. The retained test asserts exact guest results; raw guest streams
are not separately persisted. This is a positive execution observation with static frame
math, not runtime peak telemetry, a host-stack high-water measurement, a performance claim,
an aggregate-memory guarantee, every possible body shape, another platform or support
above 65,536. Subsequent source edits do not inherit this input identity.

## Independent transition oracle

The reviewed std-only frame ledger derives expectations before loading or executing
source, independently recounting admitted guest frames and retaining them through cleanup
and delivery. Candidate 01 passed three tests with fourteen IDs and 84 public paths.
Expanded attempt 02 passes the same tests with 31 variants, 35 model observations and
193 public paths: 24 tree, 27 VM, 28 native-enabled VM, 52 recorded/replayed VM,
56 recorded/replayed native-enabled VM and six REPL entries. These adapter-loop counts
are not runtime frame telemetry or independent acceptance cases.

Every synchronous/default source includes seeded VM recording/replay; native-capable
sources also include native-enabled recording/replay. Arguments are installed before
admission/effects. The adapter compares output, typed cause, limit/attempt, callee name,
root/child role, host/source site and ordered suppression descendants. Process status is
compared only where the public API exposes it. Cross-backend suppression nesting is
projected to preorder; replay still compares complete public same-backend failure carriers and
recordings. No panic text is parsed. Exact source spans, diagnostic stacks and concrete
task identities remain outside the cross-model projection.

S below means tree/VM/native-enabled VM plus VM and native-enabled recording/replay;
T omits tree; N is native-enabled VM plus its recording/replay. The mapping is to the
accepted plan, not a claim that every internal event under an ID is publicly observed.

| Accepted ID | Variants | Passing comparison and boundary |
| --- | ---: | --- |
| `entry_zero_and_one` | 2 | S: root refusal at 0 and entry at 1. |
| `four_frame_named_chain` | 2 | S: chain refusal/admission at 3/4. |
| `closures_and_function_values` | 2 | S: named/function-value and closure calls at 2/3. |
| `loops_and_sequential_calls` | 2 | S: twenty arithmetic iterations at 1 and twenty sequential calls at 2. |
| `constant_defaults_are_synthetic` | 2 | S: explicit/omitted defaults and counted ordinary callee at 1/2. |
| `refused_transferred_resource_and_inout` | 1 | S: depth-refused callee cleans transferred resources. Private pretransfer checkpoints have separate controls. |
| `cleanup_entry_at_saturation` | 1 | S: exempt implicit close at saturation. |
| `cleanup_with_one_remaining_guest_slot` | 2 | S: ordinary helper and explicit-close counting. |
| `task_roots_and_parent_ancestry` | 1 | T: nested/repeated child roots, with diagnostic ancestry excluded from child depth. |
| `first_child_limit_and_shielded_cleanup` | 2 | T: first child failure, including later waiting-sibling cleanup failure. |
| `native_handoff_and_summaries` | 3 | N: chain success/refusal. Park/resume/delivery remain abstract ledger events; private cancellation and failed-delivery controls are separate. |
| `repl_and_fresh_execution` | 2 | Six REPL entries: fresh allowances and saved-local rollback/success. |
| `primary_cause_precedence` | 8 | S: exit 0/4 and nested exit 0/7 plus cleanup exit 4, at limits 1/2. |
| `profile_and_abstract_minimum` | 1 | Default/explicit tree and VM, explicit native-enabled VM and both replay adapters; abstract 65,536 ledger/configuration arithmetic is a separate test. |

The added case 10 variant derives primary `leaf` and suppressed `cleanup_leaf`, both
attempted 3 at limit 2, followed by failing-child, waiting-child and root cleanup. Its
companion test additionally checks distinct concrete child identities, full failure replay
at seeds 41/1234 and changed-profile refusal before effects. The separate artifact test
checks entry at 0/1, chain at 3/4, twenty arithmetic iterations at 1 and twenty sequential
calls at 2, each as decoded and encoded compiler-produced images: twelve observations.
Standalone native and detached images are not ledger adapters.

Sensitivity changes only a copied symbolic failed-delivery event: early retirement admits
two helpers that correct retention refuses. No production or bytecode is mutated. Abstract
maximum arithmetic is distinct from the actual 65,536 execution above. Arbitrary schedules,
full evaluation/native translation, physical registers and all task/refused-spawn paths
remain outside this oracle. Its attempt 02 precedes the later call-ownership repair;
passing those 193 paths did not itself establish that repair. The original addendum and
its then-open case 11 label remain historical, while the later repair controls now pass.

## Combined Windows Rust gate

`g027-runtime-combined-03bca09/attempt-06` passes `cargo fmt --all`,
`cargo clippy --all-targets --locked -- -D warnings` and
`cargo test --locked --no-fail-fast`: 1,595 passed, zero failed and three existing ignored
tests across 74 reported groups, including the workspace's doctest targets. The test
command retains its complete output at SHA-256
`e1a588ed4b5a6717e3130c0af86f37506a7c3e80b2074179265253e377a6941c`.

The run binds 1,608 compiler inputs, aggregate SHA-256
`813ab9b4bb936e7324da5eaf35a3ac4f10163334865a501b17f887a154881d69`, and a separate
whole-working-tree input map. Inputs remained unchanged after formatting through the
completed gate. The host was Windows GNU with pinned Rust 1.97.1 and no stack-size or
compiler-flag override. This run includes the current canonical fixtures, independent
reference, actual portable-depth test, memory report, failure equality and native trap
repairs. Earlier scoped records retain their original source identities.

Attempts 01 through 05 remain intact. They exposed an omitted trait import, legacy REPL
expectations, fixture-policy defects, missing memory-report transfers, private-cursor
equality and stale native trap register state. Passing focused controls and attempt 06
establish the repairs; failed attempts are not counted as passing validation. Later
documentation additions supplement these records without changing their frozen maps.

## Compatibility, CLI and local package validation

`g027-runtime-extended-03bca09/attempt-01` passes forty commands and five completion
checks on the same 1,608 compiler inputs as the combined gate. These include stack-profile
Clippy on Rust 1.97.1, all-target checks on Rust 1.95.0 with and without that feature,
Wasm compiler-library Clippy, and the bare-target `wizrt` check. The Wasm check is compiler
compatibility evidence, not a Wasm guest backend.

A fresh release CLI is built in a new target directory and selected from Cargo's artifact
record. Its SHA-256 is
`233c6197de41ef2c42ccec404759e2ea2ff1146077d453c9857c5c5e7ad4d40a`.
That exact executable passes warning-free checks for all eighteen top-level v0.1/v0.2/v0.3
corpus files and their formatter check. Two clean directories produce identical 386-byte
portable artifacts from the unchanged scalar fixture, SHA-256
`e01edeb70046b70a2e4181391bf7e96cb4e460c3d583cd7b12aa97cad1aef142`.
All four local Cargo packages pass normal package verification, using the existing CI
sibling-package patches; both packaged licences match the root bytes. This establishes
local package preparation, not registry dependency resolution or publication.

The same source-bound CLI passes the five runnable site examples and the typed-hole
diagnostic case in `g027-runtime-docs-refresh/site-validation/examples-01`, including
their backend, output and authority expectations. Its compiler and executable identities
remain stable. Documentation/site maps have their own later cutoff and do not inherit
the compiler gate's whole-working-tree identity. Site validation uses Node 24.20.0,
pnpm 11.25.0 and `SITE_PUBLIC=0`; its final check and build records remain separate from
example execution. Ordinary Python controls also pass: 62 script tests, 30 audit-harness
tests and the checked scalar-vector corpus. These use local Python 3.14.3.

## Retained evidence and remaining integration

The accompanying `artifacts/g027-runtime-03bca09` archive retains exact final compiler
sources, selected validation records and the earlier failed attempts. Its portable
`verify.py` checks stored and decoded identities and the selected source/map/log joins;
it does not rerun captured producers. Final documentation/site sources retain a separate
map and scope. Executable and package caches are excluded, while the small portable
artifacts are retained as data. Compiler verification and archival integrity do not
replace hosted platform qualification or finish the other Foundation rows.
Historical algorithm runs and scoped runtime attempts retain their original inputs and
deadlines. Neither earlier failures nor their subsequent corrected attempts are relabeled.

The [worktree record](archive/worktree-consolidation-2026-09-05.md#subsequent-g-027-runtime-worktree)
retains the active implementation directory until verified integration and evidence
retention. No folder, branch, PR or required Git object is retired here. G-020's hosted
evidence and the other open Foundation rows remain governed by the existing roadmap;
this implementation makes no public switch or self-hosting compiler.

## Git line endings follow-up

After the archive above was sealed, staging identified one Rust module with CRLF line
endings: `crates/wizc/src/native/continuation.rs`. Its 386 CRLF pairs were normalized to
the repository's required LF format. The
[normalization record](artifacts/g027-runtime-lf-03bca09/README.md) retains both byte
images, the sole changed compiler-map row and the subsequent required Rust gate.

`g027-runtime-combined-03bca09/attempt-07` passes formatting, all-target Clippy and the
same complete suite: 1,595 passed, zero failed and three existing ignored tests across
74 result summaries. Its 1,608 compiler inputs are stable at aggregate
`4a963e77487e07260925ef9abf6514c2641b718cba071bae3f9887d56ac1b5f1`.
The earlier extended and site records retain their original raw source and executable
identities; this follow-up does not relabel them. This explanatory paragraph postdates
their documentation captures and the Rust gate's working-tree snapshot.

## Declaration, 2026-09-06

The runtime checkout was integrated into `main` on 2026-09-06, and G-027 was declared held
the same day on the local Windows GNU and Linux gates of the
[declaration record](milestone-declarations-2026-09-06.md); hosted platform qualification
stays the recorded limitation, and the sentences above that call G-027 open describe the
state at their own dates.

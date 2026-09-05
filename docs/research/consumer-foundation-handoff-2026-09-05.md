# Courier and Conclave Foundation acceptance mapping

This maps the owner-supplied [Courier handoff](../../courier_needs.md) and
[Conclave handoff](../../conclave_needs.md) into existing [roadmap](../../ROADMAP.md)
owners. It records consumer requirements and planned acceptance, not implemented
capabilities or an opened consumer/language gate. The original handoffs retain their
own wording and identifiers; neither is a second Ink roadmap or a language decision.
The owner will write Courier and Conclave. Ink owns its language/runtime/library
work and bounded standalone language fixtures; this mapping assigns it no work in
either project, dependent-project delivery schedule, notification duty or consumer
gate-opening action.

The reviewed Ink source is `ea4c11bbb8ff309f60d86b6d34ee1cb0f25fbd6b`, whose only
addition over `7ae3565` is the Conclave handoff. Active memory-oracle changes were
present separately. Conclave's handoff names its source
`92809b237c8f37b4b73a48467591b3041317514f`; the locally inspected Courier register is
at `d2ca136a987ecae6ff3813375b3bf7543bd6679d`. These are requirements snapshots,
not dependency pins or qualification receipts. No consumer application or host
qualification was executed for this mapping.

## Existing owners and acceptance gaps

Courier is a durable local job vendor; Conclave is a local project orchestrator.
Their overlapping requirements provide future test opportunities for G-110's existing
backend artifact-store and package/interop crucibles. They do not add a fifth crucible, require a bespoke native
broker, or replace the algorithm corpus or compiler-shaped rehearsal. The older
[AI-era investigation](ai-era-native-plan.md) mentioned Conclave, but remains a
historical proposal; this dated mapping supplies the actual consumer contracts.

G-070 owns authority-taking mechanisms, G-081 their host/data behavior, and G-082
the shared target-driver seam. G-072 owns the threat-model entry before attenuation.
[ADR-0028](../decisions/0028-stdlib-scope.md) keeps JSON, HTTP, dates and crypto
algorithms in ordinary Wizzy; only mechanisms that must mint authority belong in
the trusted core. No application verb, vendor identity, queue policy, replay key,
grant policy or store transaction belongs in a builtin.

| Shared requirement | Courier IDs | Conclave IDs | Existing owners | Concrete missing acceptance |
| --- | --- | --- | --- | --- |
| Exact process launch | WC-001 | WZ-001 | G-070, G-081, G-082 | Explicit executable/argv boundaries, required cwd and replacement environment; separately owned pipes; kernel-derived start failure, normal exit and termination; partial launch cleanup. |
| Process and descendant lifetime, shutdown observation | WC-002, WC-010 | WZ-002, WZ-009 | G-070, G-081, G-090, G-091, G-092 | Owned child scope across cancellation, panic, named exit and declared parent-termination model; graceful request then bounded escalation; signal registration/delivery lifetime; distinguish scope death, unknown ownership, drain closure and EOF. |
| Live byte I/O and timers | WC-003, WC-007, WC-014 | WZ-003, WZ-007, WZ-012 | G-049, G-051, G-070, G-081, G-082, G-092 | Listener on literal loopback with actual ephemeral port; concurrent accept/read/write and independently progressing child streams before exit; partial reads/writes, EOF and cancellation; scheduler-compatible monotonic deadlines, separate wall time, UTC RFC3339 millisecond round trips and date/duration arithmetic. |
| JSON and framing | WC-004 | WZ-005 | G-046, G-049, G-081; ADR-0027/0028 | Strict JSON value encode/decode plus bounded incremental NDJSON; raw bytes split within UTF-8 and frames; malformed/incomplete input and duplicate keys remain observable; stable re-encoding. Schema/vendor interpretation remains application code. |
| HTTP library | none | WZ-004 | G-046, G-047, G-070, G-081; ADR-0028 | Ordinary Wizzy request/response library over sockets with bounded/partial-input conformance and resource cleanup. Courier's first transport needs no HTTP; Conclave dispatch and authentication are separate application proofs. |
| Byte digest, MAC and credential mechanisms | WC-011 | WZ-006, WZ-020 | G-048, G-049, G-070, G-072, G-080, G-081; ADR-0028 | Exact-byte SHA-256 and HMAC-SHA256 vectors; incremental/whole agreement; qualified secure entropy and fixed-time verification, private secret lifetime and peer-bound channels with failure/unavailable outcomes. Functional vectors alone do not prove entropy or timing. |
| Durable single-writer filesystem | WC-005, WC-006 | WZ-008, WZ-015 | G-070, G-072, G-081 | Owned advisory exclusion; atomic replacement; file and directory barriers; append without rewriting prior content; explicit short/partial writes, failed sync and uncertain post-replace durability under a declared filesystem/fault model. |
| Qualified process identity | WC-009 | WZ-013 | G-070, G-072, G-081 | Same live subject, gone subject, PID reuse/mismatch and unavailable observation; recorded identity never itself grants authority over a later process. Immediate-process and descendant-scope identity stay separate. |
| Root-bound files and metadata | WC-008, WC-013 | WZ-014, WZ-018 | G-070, G-072, G-080, G-081, G-082 | Link-aware traversal, final-component type and opened-handle identity; directory listing and size/mtime describe the object actually used; replacement/root changes, actual volume case rules and unavailable contracts remain explicit. |
| Private creation, removal and provisioning | WC-012 (private creation) | WZ-016, WZ-017, WZ-020 | G-070, G-072, G-081 | Owner-only file creation or explicit inability; owned file/tree removal with partial effects; idempotent parent-directory creation with conflicts/errors. Conclave's complete worktree restore and precious-data ordering stay application obligations. |
| Binary representation | WC-015 | Dependencies of WZ-001/003/005/006/008/012/015/020 | G-048, G-049 | Accepted contiguous value-semantic `Bytes`, explicit UTF-8 and endian operations; do not establish permanent binary APIs with String or List<Int>. |
| Privilege placement and qualification | WC-016 | WZ-010 | G-070, G-072, G-077 to G-079 when a foreign binding is selected, G-081, G-082 | Conclave's placement decision is already DONE there. Ink owns reusable native mechanisms; policy remains Wizzy. Target mechanism selection, restrictions, private peers and evidence boundaries require Ink design and qualification, not a new Conclave shim. |
| Runnable package and build identity | WC-017 | WZ-011, WZ-019 | G-073, G-076, G-081, G-082; G-115/G-117 for eventual public distribution | A pinned standalone language package runs on a declared clean host without Rust; WZ-011's first subject is Windows. Executed-program identity binds declared source/toolchain/build inputs, survives copying and distinguishes changed inputs. Private conformance preparation does not require public publication. |

The table covers every WC-001–017 and WZ-001–020, grouped by mechanism; repeated
identifiers name shared cross-feature requirements. Consumer priorities stay
in their own registers: Courier GATE/P0/P1/P2 and Conclave GATE/P0/P1 are not Ink
milestones and are not interchangeable.

## Reconciliation of stale or overly broad handoff claims

- Courier's statement that JSON has no roadmap row is too broad.
  [ADR-0027](../decisions/0027-serialization.md) already specifies derived `Json`,
  G-046 names serializer/decoder conformance, and M2 names the ordinary outer ring.
  Bounded streaming framing and duplicate-key visibility still need explicit library
  acceptance. The consumer does not supersede derived field/schema behavior.
- Durable append/sync and process identity are not separate admitted Ink rows, but
  G-070/G-081 already own their mechanisms and host semantics. Their condensed
  acceptance omitted the required durability stages, partial effects and identity
  outcomes; the roadmap clarification makes those obligations traceable.
- Courier's older `none` cross-references now map durable append to WZ-015,
  clocks/dates to WZ-007, qualified process identity to WZ-013, and opened metadata to
  WZ-018. WC-011 overlaps WZ-020 as well as digest WZ-006; owner-only creation supports
  WZ-020 but does not by itself supply private secret/channel semantics.
- `std.fs.list_dir` already exists as an ambient text-path primitive; WC-013's
  metadata and authority-bound version are still missing. Existing root `Caps`,
  language tasks, text filesystem calls, wall-clock milliseconds and scalar
  `wizrun` do not establish scoped host processes, byte streams, monotonic timers
  or a host-capable standalone product. A Rust dependency is not a guest API.
- G-080 retains prior security-fix regressions. It does not replace implementation
  or qualification of these new host mechanisms. A path string/canonicalization
  alone cannot satisfy the opened-root/object contract the handoffs describe.
- Conclave WZ-010 closes a consumer placement decision, not Ink's G-072 threat model
  or platform support. Courier's Linux/Windows mechanism examples and one-second
  expectation are consumer requirements to qualify, not universal runtime promises.
- Courier needs neither SQLite/native C ABI nor HTTP for its first wire/log design.
  This does not remove M2's independent package/interop, native or component gates.
  Neither consumer demands multicore, actors, Shared or a compiler rewrite before
  these Foundation primitives can be designed and tested.

## Dependency order and unresolved design contracts

The existing order stays: reconcile M0, complete G-020 through G-028 before G-046
leads the corpus-driven surface batch, then finish M1 and enter M2 through G-072.
Bytes, stored-function effects, Transfer, cancellation-atomic ownership and the
failure table precede their dependent host APIs. Secure randomness retains its
existing order before networking. G-082 preserves the OS path without fake ambient
filesystem, environment or wall-clock APIs. M3 declaration, M4's eventual fixed
point and M5's public gate remain distinct; this mapping schedules no self-hosting
implementation or public action.

Before a host slice ships, accepted API examples and the owning spec/design must
settle resource ownership, suspension/wakeup, cancellation, short I/O and cleanup
failure; file/directory durability and fault scope; process/descendant identity and
parent-death limits; secret/peer authority and revocation; and build-identity scope.
Exact names, layouts, target primitives and JSON raw-value/duplicate-key APIs are
not invented here. Under GOVERNANCE, an implementation detail preserving all
observable contracts needs no new ADR; a new or conflicting language/authority
contract must follow the accepted-program and ADR process. Any native crypto
acceleration must disclose its real trust/evidence class rather than silently
widening the ordinary library's trusted boundary.

## Evidence boundaries and optional consumer receipts

Language acceptance uses standalone Wizzy programs and bounded ordinary inputs on
each declared target. Reuse the consumers' pinned expected data, recording fixture
IDs actually consumed. Include independent controls appropriate to the contract;
an inventory, static review or fixture checker supplies no execution credit.
Process interruption is not power-loss evidence. Simulation tests are distinct
from production OS durability, confinement, entropy or timing qualification.

Courier's wire/token/log cases and Conclave's vendor-execution, durable-state,
supervision, local-authority, worktree-review and qualification corpora supply the
future consumer evidence paths. Selected input/expected-data cases may inform bounded
standalone language fixtures; neither complete external corpus nor a running Courier
or Conclave becomes an Ink gate prerequisite. The existing four Ink crucibles retain
their own acceptance. Consumer corpora remain in their source repositories; this
mapping does not fetch dependencies through sibling paths or copy application logic
into Ink. The detailed handoffs retain their source locations and proof boundaries.

Any later owner-supplied consumer receipt names original WC/WZ IDs, accepted contract, one reachable Ink
revision and actual artifacts, backends/target tuple, exact commands, consumed
fixtures, outcomes and limitations. Failed, timed-out, unavailable, not-run or
inconclusive required cases remain incomplete. All consumer GATE capabilities must
coexist at the same pinned revision; separate successful branches are insufficient.
Conclave's dispatch equivalence, replay, confinement and product installation remain
its later composition proofs, executed by the owner when those applications exist.
Its gate-opening ADR and Courier's implementation gate are owned by those repositories.
These receipt requirements describe their own gates, not an Ink delivery assignment.
This reconciliation sends no external message and declares neither gate open.

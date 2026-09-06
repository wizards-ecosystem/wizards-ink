# Courier and Conclave Foundation acceptance mapping

This maps the owner-supplied Courier and Conclave handoffs into existing
[roadmap](../../ROADMAP.md) owners. It records consumer requirements and planned
acceptance, not implemented capabilities or an opened consumer/language gate. The
handoff texts were staged in this repository while the mapping was written and were
removed once it was complete; `wizards-courier/docs/wizzy-handoff.md` and
`wizards-conclave/docs/wizzy-handoff.md` remain their owning registers, and this
document is Ink's whole record of what they ask for. Neither is a second Ink roadmap
or a language decision.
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
[AI-era investigation](archive/ai-era-native-plan.md) mentioned Conclave, but remains a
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

## Requirement index

The identifiers the table groups, so a later receipt or roadmap note can name one
without reopening a consumer register. Priorities are the consumers' own: Courier
`GATE` blocks its first running instance, `P0` a corpus-green claim on Linux and
Windows, `P1` a studio switching over; Conclave `GATE` is a language-readiness
prerequisite, `P0` a privilege or data-integrity boundary, `P1` correctness, liveness
or deterministic cleanup. They order those projects, not Ink milestones, and a lower
priority never licenses omitting a dependency of an implemented consumer.

| ID | Priority | Required capability |
| --- | --- | --- |
| WC-001 | GATE | Spawn with argv never re-joined, required cwd, replaced environment, separately drainable stdout and stderr, exit as a sum of normal exit, signal death and failure to start |
| WC-002 | GATE | Children bound to the structured-concurrency scope that started them; terminate then kill, with a signal before the kill |
| WC-003 | GATE | Loopback TCP listener on an ephemeral port whose number is learned back, with concurrent per-connection read and write and leak-free close |
| WC-004 | GATE | JSON encode and decode including a line-delimited streaming form; malformed input refused; re-encoding stable |
| WC-005 | GATE | Atomic file replacement and an advisory exclusive lock proving a single writer |
| WC-006 | GATE | Append a complete line and flush it to stable storage, with the flush's failure reported |
| WC-007 | GATE | A monotonic clock, a UTC wall clock formatted RFC 3339 with milliseconds, and a timeout on a task or channel receive |
| WC-008 | GATE | Canonicalization resolving symlinks, a path's type without following its final component, and a containment predicate over both |
| WC-009 | GATE | Platform-qualified process identity (pid plus start time), an is-alive check, and kill-by-identity that never kills a reused pid |
| WC-010 | P0 | Kill-on-parent-death for spawned children: Job Object with kill-on-close on Windows, new session plus parent-death signal on Linux |
| WC-011 | GATE | HMAC-SHA256 over `Bytes`, constant-time comparison, and cryptographically secure random bytes |
| WC-012 | P0 | Create a file readable and writable by the owner only on both platforms, and report when that cannot be guaranteed |
| WC-013 | P1 | List a directory; read a file's size and modification time |
| WC-014 | P0 | Incremental read of a child's stdout and stderr as lines while it runs |
| WC-015 | P2 | `Bytes` as a value type |
| WC-016 | P2 | A decision on where OS privilege primitives live: Landlock, AppContainer |
| WC-017 | P1 | Running a Wizzy program without the Rust toolchain present |
| WZ-001 | GATE | Exact, explicit OS process launch with separate pipes and typed status |
| WZ-002 | GATE | Child and descendant lifetime bound to structured ownership |
| WZ-003 | GATE | Owned local listener and connection byte I/O |
| WZ-004 | GATE | Bounded HTTP request/response library in ordinary Wizzy |
| WZ-005 | GATE | JSON and bounded incremental NDJSON framing |
| WZ-006 | GATE | Cryptographic byte digest, SHA-256 class |
| WZ-007 | P1 | Dates, durations, parsing, formatting and arithmetic |
| WZ-008 | P0 | Atomic replace, writer lock, file and directory durability barriers |
| WZ-009 | P1 | OS interrupt and terminate observation |
| WZ-010 | GATE, closed by the consumer | Accepted placement of privilege mechanisms; a decision only, not a platform implementation or a security qualification |
| WZ-011 | GATE | An obtainable runnable language package without a compiler toolchain; first subject Windows |
| WZ-012 | P1 | Live incremental child-output reads |
| WZ-013 | P1 | Cross-instance observation of qualified process identity |
| WZ-014 | P0 | Link-aware path resolution, final-component type and containment mechanisms |
| WZ-015 | P0 | Append-only byte writes, partial-write reporting and synchronization |
| WZ-016 | P0 | File and tree removal with explicit failure |
| WZ-017 | P1 | Idempotent directory creation with parents |
| WZ-018 | P0 | Metadata and object identity from opened handles |
| WZ-019 | P1 | Executed-program build identity |
| WZ-020 | P0 | Secure entropy, fixed-time verification, private secret resources and peer-bound channels |

Courier needs neither `std.http` nor a native C-ABI store for its first wire and log
design, and neither consumer needs multicore, actors or `Shared<T>` before these
primitives exist. Neither omission narrows M2's independent package, interop, native
and component gates.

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

What each owner gains from the pressure, and the design mistake the consumer would
otherwise make plausible:

| Existing Ink work | Pressure it should exercise | Avoided mistake |
| --- | --- | --- |
| M0 law reconciliation | One consistent account of effects, resources, cleanup and failure | Starting host APIs against contradictory laws |
| G-047 stored-function effect rows | HTTP handlers, callback-bearing host APIs, service routing | Losing authority information when a callable is stored |
| G-048, G-049 numerics and `Bytes` | All binary I/O, framing, digest and secret interfaces | Treating text or integer lists as the permanent byte representation |
| G-051, G-092 Transfer and cancellation-atomic ownership | Pipes, sockets, files, accepted connections and authority handoff | Duplicated or lost handles during cancellation races |
| G-091 failure-domain table | Launch failure, process death, panic, cancellation and cleanup | One subsystem inventing an incompatible failure model |
| G-072 threat model | Child restriction, roots, revocation, secret channels, native authority | Attenuation implemented before the analysis it depends on |
| G-070 capability-taking primitives | File, process, network, time and random operations with explicit authority | Root effect permission mistaken for scoped object authority |
| G-073, G-076 package graph and provenance | Pinned standalone distribution and exact build inputs | A package name or ambient checkout treated as source identity |
| G-077 to G-079 foreign boundaries | Any platform or native dependency actually selected | Hiding trusted or opaque native assumptions behind a language API |
| G-081 host and data semantics | Paths, case, links, clocks, signals, process lifecycle, encoding, hashing | Platform differences erased into generic success |
| G-082 target driver and dependency budgets | The process, file and socket host seam and the packaged runtime | Duplicating drivers or importing host-tooling assumptions into every runtime |
| G-090 supervision | Structured reporting and isolation of service and child failures | Treating a panic as an ordinary recoverable refusal |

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
into Ink. The consumer registers named above retain their own wording, priorities and
proof boundaries; where this mapping and a register disagree, the register governs its
own project and this document governs the Ink reading of it.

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

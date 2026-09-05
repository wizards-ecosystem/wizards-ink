# What Conclave needs from Wizzy

**Consumer handoff, 2026-09-05. The Conclave language-readiness gate is CLOSED.**

Conclave needs a language in which it can own real child processes, stream their output,
keep a durable single-writer store, enforce authority at OS boundaries, and serve an
authenticated local browser and CLI. Those are the immediate consumers of the work
described here. This document gives the Wizzy team the contracts behind that statement:
which operations are missing, why their shape matters, what failures must remain visible,
which existing Ink decisions they depend on, and what evidence Conclave can accept.

This is a detailed external-consumer handoff, not a second Ink roadmap or a new language
specification. [AGENTS.md](AGENTS.md), [CONTRIBUTING.md](CONTRIBUTING.md), accepted Ink ADRs,
and [ROADMAP.md][IR] continue to govern language design and implementation order. Exact API
names, module layout, syntax and target bindings must be decided through that process.
The requirements below deliberately do not invent callable APIs or executable Wizzy
examples for unimplemented features.

On the Conclave side, [the handoff register][CR] remains the sole closed-gate backlog.
Its `WZ-*` identifiers are reused here, not replaced. A disagreement with a Conclave
contract needs an explicit decision there; a disagreement with an accepted Ink decision
needs an Ink ADR. Editing this handoff cannot silently supersede either authority.

## 1. Reading map and provenance

Read sections 2–5 first for the product, existing language foundations, complete capability
ledger and shared laws. Sections 6–10 expand every `WZ-*` requirement. Sections 11–14
connect those primitives into the actual lifetime, persistence, authority and replay
contracts. Sections 15–18 cover platforms, implementation dependencies, qualification and
the return handoff. Section 19 indexes the source documents and supplied corpora.

- [Product and ownership](#2-the-product-the-language-must-make-possible)
- [Current Wizzy foundations](#3-what-wizzy-already-supplies-and-where-that-stops)
- [All twenty registered requirements](#4-complete-registered-language-ledger)
- [Shared API laws](#5-laws-shared-by-the-host-facing-apis)
- [Processes and live output](#6-process-execution-ownership-and-live-output)
- [Networking, HTTP and JSON](#7-local-transport-http-and-raw-json)
- [Digest, time and build identity](#8-bytes-time-and-execution-identity)
- [Filesystem integrity](#9-filesystem-integrity-and-worktree-resources)
- [Credentials and distribution](#10-credentials-private-authority-channels-and-runnable-distribution)
- [Invocation composition](#11-integrated-invocation-contract-the-primitives-must-support)
- [Durable commands and recovery](#12-durable-commands-projections-and-recovery)
- [Authenticated service and artifacts](#13-authenticated-service-and-inert-artifact-delivery)
- [Replay and review subjects](#14-replay-and-immutable-review-subjects)
- [Platform qualification](#15-platform-qualification-and-explicit-unsupported-states)
- [Ink roadmap mapping](#16-fit-the-work-into-inks-existing-program)
- [Corpora and evidence](#17-conformance-assets-and-evidence-rules)
- [Completion and return handoff](#18-completion-and-return-handoff)
- [Source index](#19-source-index)

| Source | Snapshot used for this handoff | What that establishes |
| --- | --- | --- |
| `wizards-conclave` | `92809b237c8f37b4b73a48467591b3041317514f` | Accepted consumer design, register, data fixtures and pre-Wizzy evidence |
| `wizards-ink` | `7ae3565d3df32b781980f3793d98694a20127b96` | Existing language architecture and implementation references inspected for this handoff |
| Ink working tree | Active unrelated memory-ownership work was present during writing | The surrounding checkout is not represented as a clean qualified release |
| Evidence date | 2026-09-05 | A dated requirements snapshot, not a perpetual claim about either repository |

The Ink checkout advanced from `493b199` to the revision above during preparation. The
semantic-oracle and bytecode-validator work is now described in its committed status.
This handoff does not claim to have rerun those experiments. The uncommitted memory work
is outside the capability conclusions here. Line citations refer to the named source
snapshot; future edits may move them. A source link is navigation, not a dependency pin.

Relative links into `../wizards-conclave/` assume the current sibling layout. A consumer
without that checkout should obtain the named revision rather than treat a missing link
as an absent requirement. Runtime dependencies must eventually use Conclave's explicit
pin contract, not sibling-directory discovery. [C401, lines 1–100][C401]

The distinction between evidence classes is essential:

- **Inspected implementation:** a source path supports a statement about what exists.
  Inspection does not establish that a target-specific runtime test passed.
- **Accepted design:** an ADR or specification states an obligation. It is not an
  implementation or platform-support receipt.
- **Expected-data corpus:** fixture bytes and expected outcomes make a contract reviewable.
  Passing a corpus checker establishes coverage and consistency of data, not execution
  of that contract by Wizzy.
- **Observed qualification:** an executed program, exact subject, required cases, controls,
  command, result and retained evidence establish a bounded claim on a named platform.

Conclave's [pre-Wizzy evidence record][CE] contains previous observed repository, browser
and frozen-v0.1 checks. Those checks were not rerun to write this document. They establish
preparation and preserved boundaries; they do not establish a Wizzy backend, current
vendor compatibility, a successful jail proof, a language package installation or a
qualified Conclave distribution. [CE, lines 1–100][CE]

Preparation verification for this handoff, observed on 2026-09-05: all twenty detailed
WZ sections, 42 source-reference definitions, local file links, eighteen contents anchors
and cited source line bounds were checked. In an isolated checkout of Ink `7ae3565` plus
this document, `cargo fmt --all` left tracked sources unchanged,
`cargo clippy --all-targets --locked -- -D warnings` passed, and `cargo test --locked`
passed under the pinned Rust 1.97.1 Windows GNU toolchain. These are document and existing
language regression checks, not new WZ host-capability or Conclave platform qualification.

## 2. The product the language must make possible

Conclave is a local orchestration system for work on software projects. A human develops
and approves a project specification. The system records work items, assembles prompts,
chooses a declared vendor and model, launches a vendor CLI in an isolated attempt worktree,
streams observable progress, asks for human input when required, verifies and reviews
immutable candidate content, and lets an explicit merge gate decide whether integration
is permitted. The browser and CLI expose one set of operations. An overseer drives the
queue; it does not acquire the right to bypass the gate. [C003, lines 1–180][C003];
[C004, lines 1–56][C004]; [C203, lines 1–160][C203]

The target backend is ordinary Wizzy. The existing TypeScript implementation is frozen
evidence to mine, not a fallback backend to extend. There is no approved native Conclave
process broker, HTTP middleman, filesystem adapter or temporary implementation of the
future language library. The closed gate exists to expose the missing language
capabilities instead of making their absence convenient. [CA01][CA01];
[CA18, lines 28–70][CA18]

The language must support this sequence without losing ownership or inventing success:

1. Resolve an explicitly selected data root and acquire exclusive writer ownership.
   Recover accepted and committed commands before admitting new mutations.
2. Bind a local service and establish the operator through a qualified private channel.
   Admit authenticated browser or CLI operations under current grants.
3. Record command acceptance durably, then claim work and provision an owned worktree.
   A directory appearing on disk does not mean provisioning succeeded.
4. Resolve a vendor declaration into an exact executable, argument vector, working
   directory, replacement environment, prompt transport and supported invocation mode.
5. Launch an OS process in the owned, restricted invocation scope. Drain stdout and
   stderr independently while the process runs. Preserve raw stream attribution and
   validated observations as they arrive.
6. Reconcile completion, timeout, cancellation, internal rejection, a question, shutdown
   or uncertain ownership. Keep kernel status, application cause and cleanup status
   distinct. Hold resources when ownership cannot be established.
7. Preserve candidate bytes and evidence under immutable identities. Run readers of
   agent output at agent authority. Review exactly the bytes the gate later considers.
8. Commit the authoritative event history before updating projections and acknowledging
   mutations. Deliver ordered projections and bounded inert artifact bytes to authorized
   clients.
9. On restart, reconcile the same command, attempt and invocation identities. Resume
   paused human waits without silently expiring their claims or replenishing budgets.

The difficult parts are the boundaries between these steps. A child starting successfully
does not prove it is restricted. A process exiting does not prove descendants or inherited
pipes are gone. A file being visible does not prove its name and content are durable. A
hash matching does not establish ownership. A loopback connection does not identify its
caller. A successful model response does not grant permission to merge.

### 2.1 Ownership is intentionally split

| Concern | Language/runtime responsibility | Conclave responsibility |
| --- | --- | --- |
| Child execution | Exact argv, explicit environment/cwd, owned process and pipe resources, kernel status | Declaration selection, prompt transport, stage policy, budgets, terminal-cause precedence |
| Authority | Unforgeable capabilities, attenuation, qualified OS identities, restrictions and private channels | Principal/project/verb grants, approval policy, session and attempt lifetimes |
| Files | Byte I/O, handle identity, safe traversal mechanisms, locks, synchronization, replace, append, removal | Store layout, transaction ordering, precious-data classification, worktree ownership and recovery |
| Networking | Owned sockets and scheduler-compatible I/O; ordinary-library HTTP | Single dispatch table, request authorization, event cursor rules, artifact access |
| Data | Bytes, JSON, digest, dates/durations, build identity | Item grammar, canonical command encoding, replay-key composition, vendor selectors |
| Distribution | Obtainable pinned runtime/program package without a compiler prerequisite | Product package, explicit data root, migrations, install/uninstall behavior |
| Platform setup | Declared installation authority and OS prerequisites | Operator-visible product setup and qualification status |

This split is accepted, not an invitation to move application policy into a compiler
builtin. Ink's standard-library decision places authority-minting mechanisms in the
trusted core and facilities such as JSON, HTTP and crypto algorithms in ordinary Wizzy
library code. Conclave's platform decision puts unavoidable native OS bindings inside
Ink's runtime. These statements are compatible: an OS entropy source is a trusted
mechanism; Conclave's bootstrap grant policy is application code.
[I28, lines 24–40][I28]; [C402, lines 7–17][C402]

## 3. What Wizzy already supplies, and where that stops

Do not begin this work by assuming Wizzy is empty. It already has language semantics and
runtime structure that this consumer should exercise rather than bypass.

| Existing foundation | Source evidence | Boundary relevant to Conclave |
| --- | --- | --- |
| Green tasks, scopes, channels and cancellation | [Concurrency spec, lines 30–65][I11]; [status, lines 29–49][IS] | `spawn` starts a language task, not a vendor OS process; the current scheduler uses one host thread |
| Structural linear resources and derived unwind | [Resource spec, lines 168–198][I12] | Resource semantics exist; standard-library process, pipe, file and socket handle APIs do not |
| Root `Caps` checked at launch | [Authority design, lines 11–48 and 99–122][IA] | Root possession exists; attenuation and capability-taking standard-library operations remain unbuilt |
| Whole-program effect checking | [Status, lines 29–49][IS] | An effect set is not a path-bound, revocable or principal-bound capability |
| Host-effect driver and simulation hooks | [Runtime, lines 79–100, 145–250 and 261–341][IRT] | The driver currently exposes a small text/filesystem/time/random surface; it is not an OS process or networking implementation |
| Text filesystem operations | [Prelude inventory, lines 151–171][IPI]; [runtime, lines 181–212][IRT] | `exists`, `list_dir`, `read_text`, `write_text` do not supply binary streams, locks, synchronization, append, removal or descriptor authority |
| Wall-clock milliseconds and sleeping | [Runtime, lines 215–226][IRT] | `SystemTime` is not a monotonic deadline clock; a host `thread::sleep` is not evidence that I/O waits preserve task progress |
| Ordinary pseudo-random draws | [Prelude inventory, lines 151–171][IPI]; [runtime, lines 229–232][IRT] | These are not the OS CSPRNG or secret-handling contract WZ-020 requires |
| Portable scalar bytecode and detached runner | [Portable-bytecode design, lines 5–20 and 112–147][IPB] | `wzi build` and `wizrun` exist, but the portable subset excludes the resources, aggregate values, concurrency and capability entry needed here |
| Compiler and runtime conformance machinery | [Status, lines 29–49][IS] | Existing green checks do not establish support for operations absent from the guest language |

The registered builtins and module map are stronger inventory evidence than similarly
named Rust implementation details. Inspect [world.rs, lines 548–827 and 2366–2384][IW]
and [runtime.rs, lines 79–100][IRT]. A Rust dependency on JSON or entropy is not a guest
API. The language's collection `Hash` trait is not a cryptographic digest. An internal
panic/unwind signal is not delivery of an OS interrupt. The compiler's own package
version is not the executed application's build identity.

Two accepted foundations are especially relevant before host APIs are designed:

- **Bytes:** ADR-0134 and G-048/G-049 define systems numerics and a first-class contiguous
  `Bytes` value with explicit UTF-8 conversion. File, pipe, socket, digest and credential
  interfaces should consume that design. Do not establish a lasting binary interface
  using `String` or `List<Int>`. [I134, lines 51–73][I134]; [IR, lines 434–436][IR]
- **Transfer:** today's resource and `Data` restrictions do not by themselves permit
  arbitrary resource handoff between tasks. ADR-0132 and G-051/G-092 provide the accepted
  path for cancellation-atomic moves. A pipe reader or accepted socket must have exactly
  one owner even when a send, receive, cancellation or task termination races with the
  transfer. An integer wrapper around a native handle is not an ownership solution.
  [I132, lines 73–105][I132]; [IR, lines 438 and 447][IR]

The runtime already centralizes host operations and recording/simulation. Extend that
architecture through the relevant roadmap decisions. A new process or socket operation
must define its production behavior, suspension behavior, ownership, cancellation and
simulation boundary together. A recording driver's ability to replay an observation is
not a proof of the underlying OS confinement or durability guarantee.

## 4. Complete registered language ledger

These are the twenty admitted Conclave obligations as of the source snapshot. `GATE`
means a language-readiness prerequisite; `P0` means a privilege or data-integrity
boundary; `P1` means correctness, liveness or deterministic cleanup. Priority does not
mean that a P0 dependency may be omitted when its consumer is implemented.
[CR, lines 47–110][CR]

| ID | Register state / priority | Required capability | First named Conclave consumer | Closure subject |
| --- | --- | --- | --- | --- |
| WZ-001 | WIZZY / GATE | Exact, explicit OS process launch with separate pipes and typed status | Vendor CLI invocation; verifier and provisioning commands | Standalone language process program |
| WZ-002 | WIZZY / GATE | Child and descendant lifetime bound to structured ownership | Invocation teardown and worktree safety | Standalone cancellation and termination proofs |
| WZ-003 | WIZZY / GATE | Owned local listener and connection byte I/O | Board/CLI service transport | Standalone loopback program |
| WZ-004 | WIZZY / GATE | Bounded HTTP request/response library in Wizzy | One dispatch table over HTTP | Standalone HTTP conformance |
| WZ-005 | WIZZY / GATE | JSON and bounded incremental NDJSON framing | Raw vendor output and protocol data | Standalone raw-byte parsing/encoding conformance |
| WZ-006 | WIZZY / GATE | Cryptographic byte digest, SHA-256 class | Replay and immutable content identities | Known-answer and changed-input digest controls |
| WZ-007 | WIZZY / P1 | Dates, durations, parsing, formatting and arithmetic | Item timestamps, leases and quota resets | Date/time library conformance |
| WZ-008 | WIZZY / P0 | Atomic replace, writer lock, file and directory durability barriers | Item projections and durable commands | Declared filesystem/fault-model proofs |
| WZ-009 | WIZZY / P1 | OS interrupt/terminate observation | Bounded service shutdown | Signal delivery and resource shutdown observations |
| WZ-010 | DONE / GATE | Accepted placement of privilege mechanisms | Restricted process/worktree platform boundary | ADR-0018 and spec 402; decision only |
| WZ-011 | WIZZY / GATE | Obtainable runnable language package without a compiler toolchain | Eventual Conclave distribution | Standalone package on a clean Windows host |
| WZ-012 | WIZZY / P1 | Live incremental child-output reads | Console, framing and early session capture | Output observed before child exit |
| WZ-013 | WIZZY / P1 | Cross-instance observation of qualified process identity | Restart ownership reconciliation | Same-process, exited, mismatch and unknown cases |
| WZ-014 | WIZZY / P0 | Link-aware path resolution, final-component type and containment mechanisms | Worktree jail, store and artifact boundaries | Descriptor/root-bound containment evidence |
| WZ-015 | WIZZY / P0 | Append-only byte writes, partial-write reporting and synchronization | Event and command log | Append/interruption/failure proof |
| WZ-016 | WIZZY / P0 | File and tree removal with explicit failure | Worktree rollback and safe space reclamation | Complete restoration and partial-failure evidence |
| WZ-017 | WIZZY / P1 | Idempotent directory creation with parents | Store, run and worktree provisioning | Empty-root layout and existing-directory cases |
| WZ-018 | WIZZY / P0 | Metadata and object identity from opened handles | Artifact validation, containment and activity ordering | Opened-object and replacement-race evidence |
| WZ-019 | WIZZY / P1 | Executed-program build identity | Replay key and provenance | Stable/revision-sensitive/copy-stable identity |
| WZ-020 | WIZZY / P0 | Secure entropy, fixed-time verification, private secret resources and peer-bound channels | Service bootstrap, sessions and internal authority | Qualified provider/primitive/channel evidence |

WZ-010 is the only completed language row in this snapshot. It closes a placement
decision, not restricted launch, ACL support, a platform implementation or a security
qualification. Seven other GATE rows remain: WZ-001 through WZ-006 and WZ-011.

There is no additional `WZ-*` row for every design consideration in this document.
Bytes, Transfer, monotonic deadlines, partial I/O and capability attenuation are
dependencies of admitted consumers and existing Ink roadmap work. This handoff maps
them; it does not create an unbounded list of speculative features.

## 5. Laws shared by the host-facing APIs

### 5.1 Bytes cross boundaries; text is an explicit interpretation

The OS delivers pipe, file and socket bytes. A read boundary is not a UTF-8, JSON,
line or application-message boundary. Keep bytes until the appropriate bounded decoder
has enough input. Distinguish byte offsets and byte limits from character counts and
display truncation. Preserve malformed input as bounded evidence without converting it
into a plausible different payload. [C010, lines 93–126 and 157–197][C010]

Short reads, short writes, EOF, cancellation, unavailable operation and I/O failure need
distinct observations. A zero exit code does not settle unread output. Closing a pipe
after a cleanup deadline may settle ownership, but must remain distinguishable from
observing EOF. Limits and progress must be defined without an unbounded intermediate
string or an allocation proportional to an attacker's declared length.

### 5.2 Own the resource before publishing readiness

An invocation owns its process scope, both stream drains, scratch files, provisioning
future and links to its attempt, claim and seat. A store writer owns its lock. An accepted
connection owns its cleanup. Each resource must enter the lifetime mechanism before
another task can observe the associated operation as ready. Partial construction must
release what it acquired and preserve its original failure.
[C009, lines 13–32 and 135–170][C009]

Cleanup is not an unstructured best-effort callback. Ink's resource design already
specifies reverse-order derived cleanup, shielding, preservation of the primary failure
and continuation through cleanup failures. Host handles must fit those laws, including
partially acquired resources and cancellation during a transfer.
[I12, lines 183–198][I12]

### 5.3 Do not collapse observation, cause, authority and uncertainty

Keep these separate in the language/application interface:

| Fact | Example | What it must not imply |
| --- | --- | --- |
| Kernel observation | Process exited, was terminated, or failed to start | The application accepted its artifacts |
| Application cause | Deadline elapsed, user cancelled, output was rejected | A particular signal or exit code necessarily occurred |
| Ownership observation | Same qualified process is alive, gone, mismatched or unknown | A numeric PID authorizes termination |
| Durability observation | Replace visible; later directory barrier failed | The committed name survived the declared fault |
| Authority observation | This channel has the qualified operator peer | Every request made on another transport is authorized |
| Cleanup observation | Drain closed after a deadline | EOF was observed or all output was complete |

Unknown is a useful, required result. It preserves the possibility of reconciliation.
Substituting success, absence, a default path, inherited environment, zero usage or a new
invocation for missing evidence turns uncertainty into a false assertion.

### 5.4 Effects, capabilities and OS enforcement answer different questions

An effect report states the classes of operations a program may use. A capability
identifies the authority actually possessed for an operation. The OS restriction must
constrain the external vendor process, which does not execute under Wizzy's checker.
All three matter. Passing an authority check in Wizzy does not automatically restrict a
child's filesystem access; putting a process in a restricted principal does not make an
untrusted request payload authoritative. [IA, lines 36–48 and 99–122][IA];
[C402, lines 19–43][C402]

Never deserialize a capability from a path, actor name, command key, digest, PID or
historical descriptor. These are data used during authorization or reconciliation. The
runtime must bind any recovered authority to currently established OS facts.

### 5.5 Scheduling and shutdown must coexist with slow host operations

Two pipe readers must progress while the child runs. A full stderr pipe must not prevent
stdout progress; a socket client that stops reading must not freeze cancellation or a
session expiry timer. The single-threaded green scheduler makes this an API and runtime
integration requirement. Synchronous calls hidden behind an asynchronous-looking wrapper
do not establish it. The existing VM parking machinery is concentrated in task/channel
operations, not a general host-I/O reactor. [IVM, lines 4315–4340 and 4622–4632][IVM]

Specify the behavior of every potentially blocking host operation: how it suspends, how
it wakes, who owns buffers while suspended, how cancellation settles it, and how cleanup
continues if the peer stops cooperating. The mechanism belongs in the runtime design;
Conclave supplies its bounded application deadlines.

### 5.6 Qualification is a tuple and a declared fault model

Claims must identify the runtime revision, OS/version, architecture, relevant filesystem
or process mechanism, configuration and required controls. Compiler portability is not
filesystem durability. Process restart is not power-loss survival. Successful matching
of secret bytes is not an entropy or timing proof. A platform that cannot establish a
required property remains unavailable for that consumer.
[CA22, lines 56–80][CA22]; [C206, lines 8–98][C206]

## 6. Process execution, ownership and live output

### 6.1 WZ-001: exact OS process launch

**Consumers:** every vendor run and continuation, verifier/reviewer invocation, declared
toolchain command and worktree provisioner. This is the first irreducible blocker: a
language task is not an agent process. [CR, line 91][CR]

The launch contract must make the load-bearing choices explicit:

- Executable identity is separate from the argument vector. Each vector element remains
  one argument, including empty strings, spaces, quotation marks, Unicode and a leading
  dash. Do not rejoin the vector into a shell command. Platform argument conversion must
  be qualified against an independently observing child.
- Working directory is required. A caller must not accidentally execute in the service's
  current directory because a field was omitted or an empty value was defaulted.
- Environment is required and replaces inherited environment. The language must let the
  application express exactly the child environment and report platform-invalid names
  or values clearly. It must not silently import the supervisor's credentials.
- Stdout and stderr are distinct owned streams, drainable concurrently. Stdin or another
  declared input transport must have explicit ownership and closure behavior when used.
- Failure to start, normal exit and OS termination are distinguishable outcomes derived
  from the kernel. A child's printed message cannot be the authority for its exit status.
- A partially successful launch must not leave an unowned process. The launch, process
  scope and pipe acquisition protocol must define every partial-failure cleanup path.

The application resolves argv before calling the primitive. Vendor declarations define
ordered segments and whether resume arguments append to or replace a segment. A
placeholder substitutes within its containing argument, which may also contain literal
text or other placeholders; the resulting element is never split or parsed as shell
text. Unsupported modes or undeclared options are refused. Prompt-file transport
uses owned scratch outside the agent worktree. These are declaration and execution
contracts, not reasons to add vendor-specific runtime branches.
[C006, lines 36–136][C006]; [C010, lines 57–91][C010]

Environment assembly is likewise application policy: pass selected ordinary variables,
apply declared values, resolve credential references, then apply explicit clears. A clear
writes an empty value and wins. Duplicate entries within a phase and Windows case
collisions are refused. HTTP authentication headers are not environment sources.
Persist ordinary values where required for identity; persist credential reference and
rotation generation, never secret bytes or a digest derived from secret bytes.
[C010, lines 66–91][C010]; [CA21, lines 29–45][CA21]

**Language acceptance:** a standalone Wizzy program starts a controlled child; the child
independently records received argument boundaries, cwd and the complete environment;
both output streams exceed a trivial single-write example and are drained; distinct
normal-exit, termination and start-failure cases are observed. Include an inherited
sentinel that must be absent and controls that would reveal vector/environment loss.
Receipts must identify the platform conversion and executable actually used.

This closes the language primitive. It does not qualify a particular vendor build,
declaration, resume mode, confinement policy or Conclave terminal decision.

### 6.2 WZ-002: process lifetime follows structured ownership

**Consumers:** timeout/cancel handling, panic and shutdown cleanup, worktree writer
exclusion, quota accounting and attempt reuse. [CR, line 92][CR]

The owning scope must cover the OS child and the relevant descendant lifetime. Stopping
the immediate child is insufficient if another process can keep writing the worktree or
holding inherited stdout/stderr open. A PID list collected after the fact is not the
ownership model. The runtime must expose the supported platform scope and honest
observations of whether it is gone, still live or uncertain.

Cancellation must work for a child that never cooperatively blocks. Exercise normal scope
exit, cancellation, panic, named exit and termination of the owning process under the
platform's declared model. Where ordinary cleanup cannot run, qualification must establish
which OS ownership mechanism enforces the promised lifetime. Do not present the language's
cooperative task cancellation alone as proof of OS-child containment.

Conclave's sequence is: stop admission for this invocation, request bounded termination,
escalate through the qualified scope mechanism if necessary, independently settle both
drains, and only then decide whether the old owner can release its seat/worktree rights.
The application defaults are 5,000 ms graceful termination, 5,000 ms force phase and
2,000 ms post-scope-death drain time. These are positive captured configuration values,
not hardcoded runtime constants or promises that the OS always finishes in that time.
[C009, lines 79–98 and 135–170][C009]; [C104, lines 74–88][C104]

An unresolved descendant scope is held. A timed-out pipe may be explicitly closed and
reported incomplete; it must not be reported as EOF. Resource settlement and complete
output are separate facts. A successor cannot acquire the old write capability merely
because a cleanup timer elapsed.

**Language acceptance:** retained observations establish child/scope termination across
the supported exit paths, including noncooperating child behavior, and establish that
cleanup failures remain visible. Independent controls must distinguish true ownership
from a test that happened to have no surviving work. The language proof should use its
own minimal programs, not require Conclave's state machine to exist first.

### 6.3 WZ-012: live, independent pipe consumption

**Consumers:** running-agent console, bounded vendor framing, early session capture and
supervisor decisions made before process exit. Live output also supplies evidence for
lease renewal: Conclave updates activity on an observed stdout/stderr line or worktree
change, never merely because the process is alive. That renewal policy stays in the
application. [CR, line 102][CR]; [C104, lines 74–88][C104]

Return incremental byte observations while the child runs. Whole-output-at-exit capture
cannot implement the console, nor can it reject oversized output promptly. Provide
separate attribution, EOF/error/cancellation observations and ownership for each stream.
Readers must progress independently; there is no claim of a total kernel order between
stdout and stderr. Any application event order assigned later must retain its source.

Conclave maintains a framer, byte offset and bounded raw tail per stream. One chunk may
contain multiple records or only part of a UTF-8 sequence. A size rejection stops further
frame accumulation but does not abandon the process and pipe ownership needed for safe
teardown. A valid session observation is recorded immediately with its invocation even
if a later frame fails. A conflicting later session observation does not silently replace
the first: retain the conflict and refuse unsafe resume.
[C010, lines 93–155 and 157–197][C010]

**Language acceptance:** a controlled long-running child emits identifiable data, remains
alive long enough for the consumer to observe it, and emits on both streams under
backpressure. The receipt establishes observation before exit. Split-byte cases and
independent stream completion are explicit. A final concatenated string is insufficient
evidence, because it hides whether progress was live.

### 6.4 WZ-009: OS signal observation

**Consumers:** interrupt/terminate handling and bounded service shutdown.
[CR, line 99][CR]

The program must observe each supported OS shutdown signal through an explicitly owned
runtime mechanism and complete its declared handler/resource shutdown path within a
recorded bound. The language design must define registration lifetime, delivery into
task execution, repeated requests and interaction with cancellation. Internal VM panic
or unwind markers are not this facility.

Conclave handles the observation by stopping admission and reconciling ownership. Signal
delivery does not mean “release every claim.” A waiting-question claim remains paused;
an unresolved process/worktree owner remains held. A handler completing does not prove
that a descendant scope was destroyed unless the separate process evidence establishes
it. [CA22, lines 17–28 and 40–47][CA22]; [C009, lines 100–123][C009]

**Language acceptance:** use a standalone program with retained arrival and completion
observations for each supported signal. Report unsupported signal/platform combinations
as unavailable and identify the shutdown bound. Keep application claim-disposition cases
in the Conclave corpus rather than hiding them inside a language signal wrapper.

### 6.5 WZ-013: cross-instance process observation

**Consumers:** restart recovery of attempts with prior external execution and deciding
whether a worktree can safely be reused. [CR, line 103][CR]

A bare numeric PID, including `claim.pid`, is diagnostic data. A separately recorded
qualified process identity is durable reconciliation evidence. The runtime must
qualify that identity using the platform's process creation identity, boot/session context
or equivalent facts, and later distinguish the same live process, an exited process,
identity mismatch/PID reuse and unavailable identity. A mismatch must never authorize
acting on the unrelated process currently carrying that number.

The observation must state its scope: immediate process identity is not descendant-scope
identity, and neither is stream completion. Reacquiring the store writer lock only proves
that another store writer is excluded; it does not prove the former vendor process is
gone. Any re-established authority must be based on current qualified facts, not trust in
serialized handles or copied store metadata. [CA22, lines 40–47 and 93–100][CA22]

**Language acceptance:** independent cases cover the same live subject, a gone subject,
reused/mismatched identity and an unavailable observation. The proof records which target
identity fields establish correspondence and includes a control that would detect
incorrectly treating the bare PID as ownership. Conclave then composes these observations
with claim, descendant and drain reconciliation.

### 6.6 WZ-010: privilege placement is decided; mechanisms still need qualification

**Consumers:** restricted vendor launch, verifier/reviewer isolation, worktree filesystem
rights and optional sleep inhibition during owned work. [CR, line 100][CR]

The completed obligation is the accepted placement decision: typed privilege resources
and native OS bindings belong in Ink; scheduling, worktree policy and approval remain
ordinary Conclave Wizzy code. Installation account/privilege setup belongs to the language
distribution with explicit operator setup. Normal dispatch must not silently elevate.
[CA18, lines 28–70][CA18]; [C402, lines 7–17][C402]

The runtime must eventually establish a restriction receipt before an invocation becomes
ready: qualified principal, policy identity, bound roots/objects, descendant scope and
verified capabilities. A vendor's own tool permissions supplement this boundary; they do
not establish the OS restriction. A verifier or formatter reading agent-authored input is
also at agent authority, even if its executable was selected by a trusted operator.

Optional sleep inhibition is a scoped OS resource with explicit availability and cleanup.
It grants no additional filesystem, process or service authority. Its absence must be
represented according to the declared consumer requirement; it is not a reason to add a
permanent privileged Conclave helper.

Do not reopen this completed placement row merely because implementation remains. Track
the actual mechanisms and proof with their owning Ink work and the Conclave platform
qualification contract. No supported Windows, Linux or macOS Conclave runtime is claimed
by the placement decision.

## 7. Local transport, HTTP and raw JSON

### 7.1 WZ-003: owned loopback networking

**Consumers:** the local board service, CLI requests, authenticated event stream and
artifact delivery. [CR, line 93][CR]

The language needs an owned listener, accept, incremental connection byte reads/writes
and deterministic close. Define address binding, actual bound address/port observation,
partial I/O, peer information, failure and cancellation. Listener and accepted connection
lifetimes must fit resource cleanup and Transfer. A slow client must not block all other
task progress or suppress an expiry/cancellation wakeup.

The first Conclave service binds literal `127.0.0.1`, publishes the actual bound port,
refuses non-loopback peers and requires the exact origin/authority. Aliases, proxy
forwarding overrides and redirects are not alternate paths into this contract. These
are application restrictions over the networking mechanism, not proof of caller identity.
[C012, lines 10–25][C012]

**Language acceptance:** a standalone program accepts a loopback request, reads bytes,
writes a response and closes without retaining listener/connection resources. Include
connection failure and cancellation/cleanup observations appropriate to the declared
contract. This can be a minimal language program; it need not know any Conclave verb.

The future CLI uses the same service/dispatch authority. It must not fall back to direct
store access when the service is unavailable. Remote service, TLS termination proxies,
distributed agents and a public network API are outside this initial consumer contract.
[C004, lines 301–324][C004]; [C012, lines 10–17][C012]

### 7.2 WZ-004: bounded HTTP as ordinary library code

**Consumers:** request/response handling around the shared dispatch table and the
streaming transports. [CR, line 94][CR]

Build the protocol layer in ordinary Wizzy over WZ-003. It must parse bounded requests,
reject malformed input, construct responses and close resources on success and failure.
Its accepted design must name framing, parser limits and partial-input behavior so
Conclave can select explicit bounds. Do not invent a Conclave router in native code to
demonstrate that a socket works. [I28, lines 24–40][I28]

The application envelope is `{verb,args,actor,idempotency_key?}` with a success or refusal
response and, where specified, `committed_seq`. The payload actor is an assertion checked
against independently established authority. Mutating operations require an idempotency
key; the same authorized request identity returns its original response. A lost reply
requires lookup of the original command, not another new mutation token. An
acknowledgement does not advance the browser's applied event cursor.
[C004, lines 34–56 and 286–324][C004]; [C108, lines 20–71][C108]

**Language acceptance:** standalone request/response conformance, bounded malformed and
incomplete input, and resource closure. Full Conclave verb coverage and CLI/HTTP
equivalence are CN-008 after backend implementation. Requiring that product proof before
allowing its implementation would recreate the gate cycle ADR-0019 removes.
[CA19, lines 21–46][CA19]

The application subsequently adds session authentication, project checks, browser origin
rules, command reconciliation, event framing and artifact response headers. Successful
HTTP parsing is not acceptance of any of those policies.

### 7.3 WZ-005: JSON values and incremental NDJSON

**Consumers:** raw vendor envelopes, command arguments, responses, event records,
declarations/qualification data and ordinary structured interchange.
[CR, line 95][CR]

The generic library must decode and encode JSON values, preserve the distinctions needed
by application schemas, detect malformed/incomplete input and support bounded diagnostics.
The framing layer consumes bytes incrementally and preserves split UTF-8 sequences. It
must not assume each OS read is a line or a complete JSON value. Duplicate object keys
must be detectable before Conclave constructs canonical command identity; silently
collapsing them would erase evidence needed for refusal.

Conclave's execution contract has two framing modes:

| Mode | Acceptance boundary | Required incomplete-input behavior |
| --- | --- | --- |
| Lines / NDJSON | A complete LF-terminated frame, strict UTF-8, then a complete JSON value | A nonempty unterminated EOF tail is truncated even if it resembles valid JSON |
| Document | One bounded complete JSON value at EOF | Invalid input is rejected with bounded evidence unless the declared application document-salvage contract applies |

The generic JSON decoder remains strict. The vendor declaration may explicitly permit
application salvage within a bounded document; that procedure never applies to line
frames or malformed UTF-8. Salvage is not an implicit parser fallback or permission to
invent missing vendor facts. [C010, lines 100–102][C010]

Each stream has independent offsets and framing state. The CR byte in CRLF participates
in byte accounting. The first byte exceeding a frame bound is recorded; accumulation
stops, the application requests artifact-rejection teardown, and drains continue toward
safe settlement. The application defaults are 1,048,576 bytes per frame, 262,144 bytes of
raw tail per stream and 1,024 bytes of diagnostic evidence. Display/result bounds measured
in characters are separate, including the 50,000-character result and 2,000-character
limit-hit sample. [C010, lines 93–126 and 157–197][C010]

Generic JSON support should not acquire Conclave-specific restrictions by accident.
Conclave's canonical command schema requires safe integers in relevant positions; that
does not mean the general JSON library forbids all fractional numbers. Likewise the
library decodes vendor envelopes to values; selectors, session interpretation, usage,
questions and terminal policy belong in the declaration/execution layer.
[C108, lines 30–39][C108]; [CA22, lines 24–39][CA22]

**Language acceptance:** standalone programs consume representative raw envelope bytes,
exercise every admitted split offset including multibyte UTF-8, reject malformed and
incomplete input with bounded diagnostics, and re-encode stably. Include duplicate-key
visibility and changed-bound controls where required by the chosen decoder contract.
The existing vendor-execution corpus supplies input and expected-data references; it is
not a requirement to build a vendor supervisor in the JSON library.

## 8. Bytes, time and execution identity

### 8.1 WZ-006: cryptographic digest over exact bytes

**Consumers:** prompt, worktree, argv, environment identity, build/declaration/procedure
identity, command arguments, artifacts, fixture manifests and review subjects.
[CR, line 96][CR]; [C102, lines 154–217][C102]

Provide a SHA-256-class cryptographic digest of bytes with a stable defined result
representation. It must distinguish exact byte inputs independently of locale, platform
line-ending conversion, hash-map iteration or Unicode normalization. A collection hash
optimized for lookup is not a content-addressed cryptographic identity.

The digest algorithm belongs at the library layer accepted by Ink's stdlib decision.
Any trusted target acceleration or foreign implementation must carry its real evidence
class. The consumer needs the byte contract, not a compiler builtin for “hash this
Conclave replay key.” Incremental consumption should fit bounded file/stream I/O; the
application must not need an unbounded whole-artifact string to identify content.

**Language acceptance:** known-answer byte vectors, identical-input controls and
changed-input controls on the pinned language build. Include boundary-length and
incremental-versus-whole-input agreement according to the adopted digest API. State which
algorithm was executed; formatting a placeholder digest into a fixture is not execution.

Full replay-key composition, real-run replay and review identity remain product proofs.
A matching content digest never grants filesystem authority, proves that a path still
names the same object, or proves that the current reviewer approved those bytes.
[CA19, lines 21–46][CA19]; [C208, lines 131–163][C208]

### 8.2 WZ-007: calendar values, durations and distinct clocks

**Consumers:** human-readable item timestamps, lease expiry, rolling quota windows,
vendor reset time, session expiry and retained-command result expiry.
[CR, line 97][CR]

The language/library needs parse, format, comparison and arithmetic over dates and
durations. Conclave stores RFC3339 UTC millisecond timestamps where specified and needs
lossless round trips for its corpus. Calendar parsing, an absolute timestamp and elapsed
monotonic time are different concepts. A daylight-saving transition must not corrupt a
duration-based lease calculation. A wall-clock jump must not silently become extra
elapsed execution time or a fresh invocation budget.

The current `now_ms` is a wall-clock observation and `sleep_ms` uses a blocking host
sleep. Those implementations do not establish monotonic deadlines, scheduler-integrated
timers or persisted clock recovery. G-081 already owns the host time semantics; the
consumer requirements should inform that work rather than create another clock model.
[IRT, lines 215–226][IRT]; [IR, line 527][IR]

Vendor reset parsing belongs above the general date library. Spec 204 defines precedence
among supported ISO/absolute/calendar/retry/relative forms, an explicit cap, and persisted
computed clocks. A weekly reset advances a week rather than accidentally selecting next
year. Unknown text is not license to guess an attractive reset time. Recorded reset
clocks survive restart according to application policy.
[C204, lines 67–138][C204]

**Language acceptance:** every admitted timestamp round-trips; date comparison and
duration addition handle the corpus boundaries; a lease spans a daylight-saving boundary
correctly; the general operations support the declared reset formats. Product acceptance
then verifies reset precedence, backoff and restore policy over these operations.

Application constants include a five-hour default quota window, fifteen-minute base
backoff, eight-day maximum block and capped backoff exponent of six; command-result
retention is thirty 24-hour days with an inclusive expiry boundary. These belong in
Conclave contracts and expected data, not in runtime timer primitives.
[C204, lines 67–78][C204]; [C108, lines 66–71][C108]

### 8.3 WZ-019: identity of the program that is executing

**Consumers:** the Conclave build component of the replay key, provenance and evidence
subject attribution. [CR, line 109][CR]

The running program must read an identity bound to the executed application build,
including the declared source/toolchain inputs. It must not be a caller-controlled
environment value that lets an old binary claim a new revision. A compiler package
version describes the compiler package, not necessarily the application it compiled.

Define the build identity's input scope and reproducibility assumptions explicitly.
Under the same declared source/toolchain/build inputs, identity is stable; a different
source revision changes it; copying the built artifact to another host preserves it.
Dirty source inputs need an honest content identity or refusal under the build contract,
not a clean revision label that hides modifications.

This identity is immutable build provenance, not a remote-attestation mechanism or a
secret credential. It must be readable through the supported execution/distribution path
and carried into receipts without trusting a mutable source checkout beside the binary.

**Language acceptance:** build the same declared inputs twice, build changed source,
observe both identities from execution, and observe an unchanged artifact after copying
it. Retain the input manifests and artifact digests. Conclave later includes the value
in its application-owned replay encoding and qualification receipts.

## 9. Filesystem integrity and worktree resources

### 9.1 WZ-008: atomic replacement, writer exclusion and durability

**Consumers:** the single-writer store, item projections, command acknowledgement and
recovery. [CR, line 98][CR]

Expose atomic replacement, an advisory writer lock and explicit synchronization of file
content and directory entries, or a qualified platform equivalent. Each operation must
report failure and unsupported required behavior. A replace operation by itself cannot
justify a durable acknowledgement. A lock must have explicit resource lifetime and
conflict behavior; a second writer must be excluded before it mutates the store.

Separate at least three observations: bytes written, destination replacement visible,
and required persistence barriers completed. If a file barrier fails, the caller must
be able to stop before dependent replacement. If the directory barrier fails after a
successful replacement, the new name may already be visible but its required durability
is uncertain. Report that situation; do not fabricate a rollback to the old file or
return a generic success that erases the failed barrier.
[CA22, lines 56–80][CA22]

**Language acceptance:** standalone cases establish the following within a named
filesystem and fault model:

1. Interruption before replacement leaves the old destination intact.
2. Acknowledged new bytes and name survive the declared fault after all required barriers.
3. File-sync failure prevents dependent replacement and durability acknowledgement.
4. Directory-sync failure after replacement is visible as uncertainty.
5. A platform/filesystem tuple unable to supply a required barrier is refused/unqualified.
6. A second writer cannot enter the protected write sequence while the first owns it.

Receipts must say whether the fault was process interruption, OS restart or some other
declared model. Do not generalize a process restart test into power-loss durability.
The application store protocol then uses these observations in its own transaction
sequence; the runtime must not become a Conclave transaction engine.

### 9.2 WZ-015: append without rewriting history

**Consumers:** complete event records, accepted/committed command history and durable
external-effect intent. [CR, line 105][CR]

Provide append of bytes without reading or rewriting prior content, explicit partial-write
and failure observations, and a synchronization barrier whose failure propagates. The
application needs to know when a complete record and its LF terminator have been written
and when durability was established. A truncating text rewrite is not an append API.

Conclave's event sequence has one writer and complete LF-delimited records. A live reader
waits for a partial tail; it must not invent an event from incomplete bytes. Exclusive
startup recovery may quarantine an incomplete tail under the log contract. An error after
some bytes were appended is not equivalent to “nothing happened,” because recovery must
inspect the resulting boundary before new writes proceed.
[C102, lines 20–58][C102]

**Language acceptance:** append ten thousand fixed records without reading prior content.
After the declared interruption fault, every previously synchronized complete record
remains intact. The unsynchronized tail may be absent, complete or explicitly partial;
the observed state is recorded. Injected append, partial-write and sync failures must
propagate and cannot produce a successful durability acknowledgement. Retain the actual
record bytes and filesystem/fault-model identity. [CA22, lines 56–80][CA22]

This is a generic file primitive proof. It need not decide command deduplication,
application event ordering, state transitions or replay semantics.

### 9.3 WZ-014: link-aware containment bound to real objects

**Consumers:** worktree jail, data-root access, artifact retrieval, rollback and disposal.
[CR, line 104][CR]

The original register names canonicalization, final-component type without following it,
and containment built on both. The later worktree contract makes the intended guarantee
more precise: a canonical display path is diagnostic information, not continuing
authority over an object. The runtime needs qualified root binding and operations that
cannot silently follow an escaping link or a replaced root between validation and use.
[C208, lines 29–44][C208]

The platform contract must account for actual volume case rules and filesystem object
identity. Lexical prefix matching, unconditional lowercasing and a one-time path check
do not establish this. Windows requires qualified volume/file identity and an opened
directory handle with reparse/replacement behavior accounted for; Linux and macOS need
their qualified opened-root and object-identity equivalents. The exact mechanism is Ink
design work, not a cross-platform string algorithm promised by this document.

Containment must compose with creation, metadata reads, immutable artifact access and
recursive disposal. A caller must be able to refuse an unsupported identity or traversal
contract before acting. A historical root descriptor is input to reconciliation; it does
not recreate authority over whatever currently occupies the same path.

**Acceptance boundary:** language-level root/handle and link-replacement cases establish
the mechanics on a named target. The Conclave corpus supplies the known incorrect
containment forms and expected refusal behavior. Full jail and stale-owner disposal
qualification belongs to the implemented product on the qualified runtime. Fixture
coverage alone cannot establish an OS restriction.

### 9.4 WZ-018: metadata belongs to the opened handle

**Consumers:** ordering activity by actual modification time, validating artifact type
and length, checking root identity and avoiding check/open disagreement.
[CR, line 108][CR]

Expose modification time, size and file/directory/link discrimination from an opened
handle, with the identity needed by the qualified platform contract. A path-based `stat`
performed before a separate open can describe a different object from the one later read.
The API must let the application bind validation to the object actually used.

Artifact delivery needs stronger composition than “the size looked right once.” The
object must be qualified immutable storage outside agent write authority, its descriptor
must identify exact bytes and length, and the active read must pin it against ordinary
eviction. A hash and length observed on a mutable agent-controlled path do not turn that
path into immutable storage. [C012, lines 178–224][C012];
[C208, lines 131–163][C208]

**Acceptance:** metadata describes the opened subject; replacement/link identity mismatch
is refused; activity ordering uses observed modification time rather than a filename or
directory enumeration accident. Record platform timestamp precision and identity limits.
An unsupported final-component or immutable-read guarantee remains explicit.

### 9.5 WZ-016: removal that supports honest restoration

**Consumers:** attempt rollback, removal of agent-created paths, worktree disposal and
reclamation of regenerable data. [CR, line 106][CR]

The language needs file and directory-tree removal, explicit errors and ownership-aware
composition with the root/handle contract. Conclave chooses which roots and descendants
may be removed. The primitive must not turn a caller's string into permission to traverse
an unrelated target, and partial removal cannot be reported as a complete restore.

A baseline records path presence, type, byte digest and restorability, including tracked
modified/staged and untracked non-ignored files. Retained baseline bytes must exist before
the application claims restoration is possible. Rollback restores modified/deleted
baseline content, removes new paths within the attempt's owned scope and retains
excluded/ignored paths. A tracked-file checkout that leaves a newly created untracked
file is partial. Missing baseline bytes, root mismatch or unknown ownership holds the
attempt for reconciliation. [C208, lines 46–64][C208]

Before disposal, preserve selected valuable diffs, files and diagnostic evidence in
precious storage with validated descriptors. If preservation fails, do not erase the
remaining source and claim a successful backup. A stale cleanup for an older generation
must refuse to delete a successor's directory. These are application ordering and
ownership rules implemented using the runtime's qualified operations.

**Acceptance boundary:** generic removal reports success, failure and partial effects
accurately. Product restoration cases show that the recorded baseline really returns,
including removal of added paths, and that preservation failure/unknown ownership is held.
No existing TypeScript restore helper should be expanded to implement this blocked work.

### 9.6 WZ-017: idempotent directory provisioning

**Consumers:** per-project store, run directories, attempt worktrees, cache and precious
evidence directories. [CR, line 107][CR]

Provide directory creation including missing parents, with success when the required
directory already exists and a clear failure when a conflicting object or authority
boundary prevents creation. Define the behavior of partial parent creation and its owned
cleanup. An existing path is not automatically a directory, a safe root or a ready
worktree.

Conclave resolves the data root explicitly: CLI `--data-root`, then `CONCLAVE_DATA_ROOT`,
then user configuration. It does not guess from the current directory. The future store
must be provisionable from an empty approved root on a clean host. A retry after partial
creation reconciles its owned phases and does not treat directory existence as proof that
checkout, confinement and toolchain validation completed.
[C105, lines 15–43][C105]; [C208, lines 8–27][C208]

**Acceptance:** create the specified store layout from nothing and repeat creation without
error; conflicting file and unavailable authority cases remain failures. Application
provisioning separately verifies the descriptor and readiness sequence.

## 10. Credentials, private authority channels and runnable distribution

### 10.1 WZ-020: secure primitives below application grant policy

**Consumers:** local operator bootstrap, browser/CLI session verification, service secret
storage and supervisor-owned internal request channels. [CR, line 110][CR]

Conclave needs all of the following before it exposes spec 012 authority:

| Mechanism | Required contract | Insufficient substitute |
| --- | --- | --- |
| OS CSPRNG | Exact requested secret length; qualified entropy provider; typed failure/unavailable; no weak fallback | Ordinary `std.random`, timestamps, counters or a digest of predictable input |
| Secret verification | Qualified fixed-time verification of fixed-length expected secret bytes | Ordinary JSON/string equality or functional matching tests alone |
| Private secret resource | Owned private lifetime and restricted exposure, including cleanup behavior | Persisted text, an agent-readable environment variable or a diagnostic log |
| Operator handoff channel | Private launch-established channel with independently qualified OS peer identity | An account name supplied in a request, stdout or an unauthenticated HTTP route |
| Owned internal channel | Capability-bound lifetime, principal/scope association and revocation support | Knowing a run ID, command key or actor string |

The first service uses 256-bit secrets. Generation must either return the exact required
bytes from the qualified provider or a typed failure. No fallback is allowed when entropy,
private storage or qualified handoff is unavailable. The runtime/channel contract must
keep secrets outside agent authority. If the service stores a cryptographic verifier
instead of raw session bytes, it still needs the prescribed generation, verification and
channel guarantees. [C012, lines 27–85][C012]; [CA23, lines 62–69][CA23]

Functional vectors establish match/mismatch and encoding behavior; they do not establish
entropy quality or constant-time execution. Qualification records the actual entropy
provider, verification primitive, implementation/evidence class and channel identity
contract. Simulation may substitute an explicitly fake provider for deterministic tests,
but that result must not be presented as production secret qualification.

The trusted mechanism ends at secure bytes, owned private resources and qualified peer
identity. Conclave decides which projects and verbs a principal receives, when bootstrap
is consumed, when sessions expire, and how attempt generations revoke authority. Do not
move this grant policy into a native authentication service.

These service credentials are separate from vendor login material, command idempotency
tokens and vendor session identifiers. None can be reused as another's authority. Paid
vendor credential availability is a separate lifecycle and qualification observation.
[C012, lines 77–85][C012]; [C006, lines 107–136][C006]

### 10.2 WZ-011: distribute a standalone language program

**Consumer:** eventually shipping Conclave to an operator who does not build the Wizzy
compiler. The language gate proof itself uses a standalone Wizzy conformance package.
[CR, line 101][CR]; [CA22, lines 35–39][CA22]

Provide a pinned package and documented commands by which a clean Windows host without
Rust or a compiler toolchain can obtain and run that program. Identify the package,
runtime, target and program bytes and preserve observed installation/run evidence.
Missing runtime, incompatible package or unsupported target must fail clearly.

There is already a build command and detached scalar runner. The current portable
contract excludes resources, concurrency, aggregates and capability entry, and `wizrt`
has a `no_std` plus `alloc` runtime without ambient host process/filesystem/clock access.
This is valuable existing distribution architecture, but it is not evidence that an
arbitrary future Conclave program runs through that path. Qualify the exact standalone
package and state what execution surface it covers. [IPB, lines 112–147][IPB]

The language proof need not install Conclave, create its store or run its pipeline.
Those are later product-package obligations. Nor should a trivial standalone package be
represented as proving that all process, filesystem and authority facilities coexist in
one usable backend. The gate-opening evidence must still identify the single Ink revision
at which every GATE row is actually supplied.

Later Conclave distribution tests include a path containing spaces, an unrelated cwd,
an explicit data root, offline dependency handling, missing executables, incompatible
builds and uninstall preserving precious data. An installer manifest is not observed
installation or operation. Building that product installer before a distributable
product exists remains stopped. [C206, lines 112–126][C206]

## 11. Integrated invocation contract the primitives must support

This section is application design context, not a request for runtime-specific Conclave
state. It makes the required composition of WZ-001/002/005/009/012/013 and authority
resources concrete.

### 11.1 Keep the identities separate

| Identity | Meaning | Invalid substitution |
| --- | --- | --- |
| Project | Stable store-owned project and grants | Remote URL or directory name |
| Worktree | Owned mutable resource | Content digest |
| Attempt and generation | Writer/reviewer ownership and revocation boundary | Current PID |
| Run | Recorded execution context | Vendor session |
| Invocation | One external start and its complete owned lifetime | A later resumed process |
| Vendor session | Identifier captured from a complete valid identifying frame; resume needs separate qualification | Permission to retry an uncertain command |
| Process identity | Qualified current OS subject | Bare numeric PID |
| Connection/session | Transport and authenticated client lifetime | Stable human actor |
| Command key | Durable request reconciliation identity | Authentication capability |

[C009, lines 13–32][C009]; [C012, lines 19–25 and 111–147][C012];
[C208, lines 8–27][C208]

### 11.2 Admission and execution are recorded transitions

Resolve declarations, budgets and authority before publishing an invocation as ready.
The vendor qualification manifest identifies actual executable path/build digest/version,
declaration identity, platform and mode. An unknown or incompatible contract is not a
qualified one. Source-derived fixtures preserve known legacy behavior; they are not
fresh captures from a current installed vendor. [C010, lines 14–55][C010]

Provisioning has one owned future that settles with its original result. Durable intent
precedes effects. Once external execution may have occurred, fallback requires the
declared reconciliation evidence. A known failure before start can permit a policy
fallback; an uncertain start cannot be made safe by blindly selecting another vendor or
generating a new command token. Provider resume capability does not establish command
deduplication. [C009, lines 13–32][C009]; [C010, lines 128–155][C010]

Usage that is unobserved stays unknown; measured zero stays zero. Attempt limits do not
reset on restart, continuation or vendor fallback. Keep resolved model identity rather
than an unstable selector such as an unrecorded default.

### 11.3 A terminal decision has several independent inputs

Spec 009's terminal decision table applies precedence across accepted causes and
kernel/artifact observations: lost ownership, timeout, user cancellation, shutdown,
artifact rejection, question, start failure, process failure, artifact failure and
completion. Those branches are not all supervisor causes. The implementation must use
the authoritative table, including its evidence
and ordering rules; this prose is not another transition table to maintain.
[C009, lines 34–77][C009]

The key runtime obligation is to preserve the observations that let that table be applied.
If malformed output triggers internal teardown, the later process termination must not
rewrite the reason as a user's cancellation. Preserve the original validation failure
and its evidence. Exactly one terminal decision is durably ordered; a later cancellation
of an already-terminal invocation returns that fact rather than creating another terminal
event. Completion of execution remains separate from review, merge and artifact delivery.
[CA21, lines 9–27 and 47–62][CA21]

### 11.4 A waiting question ends the invocation, not the attempt

After the question's invocation is terminated and both drains settle, the worker seat may
be released. The attempt and worktree remain; the claim is held and its TTL/backstop is
durably paused. Restart cannot turn a human wait into an expired claim. This is why a
generic “on shutdown, release everything” wrapper is wrong.
[C009, lines 100–123][C009]; [C104, lines 12–57][C104]

Answer acceptance and consumption are durable distinct identities. Continuation creates
a new invocation/run in the same attempt and retains the applicable absolute budgets.
Use qualified vendor resume when available, or an explicitly marked lossy fresh-context
mode when the contract allows it. Otherwise an accepted answer remains pending. Retrying
an answer must not create duplicate continuations. [C107, lines 56–109][C107]

### 11.5 Teardown only releases what the evidence settles

No old writer may remain before a worktree is reused. Process-scope death and both drain
settlements are required observations. A close imposed after the output deadline is
explicitly incomplete output. Unknown process/root identity remains held. An older
generation's cleanup or callback cannot revoke or delete a successor's resources.

The language should expose mechanisms and typed observations that make this implementable
without polling arbitrary process lists, detached cleanup threads or unowned native
resources. Application-specific claims and cause precedence stay in Wizzy code.

## 12. Durable commands, projections and recovery

The first useful backend slice should exercise durability before it can spend vendor
quota. Specs 102 and 108 distinguish the append-only record of who changed state from
the current file projection of what an item says. The browser, CLI and hand-edited file
cannot become competing writers with different durability semantics.

### 12.1 The ordering that acknowledgement promises

The application transaction sequence is:

1. Validate the authorized command identity and canonical arguments.
2. Append command acceptance and synchronize it before dependent external execution or
   admission.
3. Record the pending mutation events according to the store contract.
4. Append the committed command record, including original response, mutation sequence,
   relevant timestamps and artifact/subject descriptors.
5. Synchronize the commit record.
6. Update the readable projection through atomic replacement and its required barriers.
7. Only then return the original terminal response with the appropriate `committed_seq`.

[C108, lines 73–100][C108]

An admitted refusal also commits its original error response, with an empty mutation
sequence list where specified. Schema/authentication refusals before admission do not
spend the token. Durable duplicate/result handling is not limited to successful state
changes. [C108, lines 96–100][C108]

Each failed barrier blocks dependent work and acknowledgement. A failure after a visible
replacement retains uncertainty; it is not an excuse to overwrite history with a guessed
successful state. The runtime supplies append/sync/replace/lock observations; the store
supplies this application transaction.

### 12.2 Restart is reconciliation, not automatic re-execution

A durable commit with a missing projection rebuilds the same projection without rerunning
the external effect. An accepted command without a terminal observation remains pending
until reconciled. Hand edits whose expected predecessor disagrees with recorded state
produce a conflict/hold rather than overwriting the user or forging a transition.
[C108, lines 96–119][C108]; [C102, lines 130–152][C102]

External process starts, pushes and merges need durable intent plus authoritative
observations. A file transaction cannot guarantee exactly-once execution of an external
effect. When a reply is lost, query/reconcile the existing identity. Do not issue the
effect again merely because its result was not observed.
[C108, lines 110–115][C108]

The durable command identity is `(scope, authenticated actor, verb, idempotency_key)`.
Scope is the stable project ID, or stable store instance ID for the specified global
verbs. The caller generates one token of 16–128 ASCII letters, digits, `_` or `-` before
the mutation. Equal arguments under a new token can mean a new operation; different
arguments under the same identity are a `command-arguments-changed` conflict and cannot
replace the original command. [C108, lines 14–43][C108]

`command.get` returns `not-found`, `pending`, `committed` or `expired` according to the
authoritative log. Rebuild an evicted lookup index before claiming `not-found`. Committed
results expire inclusively after thirty 24-hour days, but the identity remains spent:
tombstones retain scope, actor, verb, key, argument digest and terminal sequence for the
scope's lifetime. Retrying an expired identity returns `command-expired`, never execution.
Keep the original token after timeout, uncertain reply or pending status rather than
automatically minting another. [C108, lines 51–71][C108]

### 12.3 Precious and regenerable bytes have different cleanup contracts

Precious storage includes authority metadata, credentials/declarations where specified,
items/specifications/approved skills, history, provenance and preserved evidence.
Regenerable areas include caches, clones, ordinary work/run output under the declared
policy. The exact classification is in spec 105 and must be followed by clear-space
operations. A paused claim prevents disposal of its owned worktree. Preserving evidence
precedes destructive cleanup; preservation failure holds the attempt.
[C105, lines 57–91 and 120–135][C105]; [C108, lines 172–188][C108]

### 12.4 Item parsing remains an application codec

Conclave's frontmatter is a restricted grammar, not a request for a general YAML parser.
It preserves unknown keys, comments, ordering, untouched bytes and newline behavior while
canonicalizing modified and added entries. This includes modified authored fields;
untouched machine fields remain byte-exact too. LF/CRLF selection uses the specified
frontmatter entry-line counts, excluding fences/body, with LF for the empty default.
The human and machine regions have different authority. [C101, lines 9–30, 87–128 and
134–251][C101]

Do not implement this codec, state machine, replay-key algorithm or merge gate inside a
JavaScript checker to get executable tests before Wizzy exists. The supplied corpora are
expected data. A parallel working implementation would violate the very boundary this
handoff is intended to unblock.

## 13. Authenticated service and inert artifact delivery

### 13.1 Bootstrap and session policy that WZ-020 must enable

The launch-established private operator channel issues a one-use, instance-bound
bootstrap with a sixty-second lifetime. It selects browser or CLI, existing projects
and optionally store-administration scope, intersected with current ownership grants.
The caller cannot choose a principal in the bootstrap exchange request. There is no
unauthenticated HTTP issuance route. [C012, lines 37–58][C012]

The operator enters the bootstrap in the browser form or hidden CLI input. Do not put it
in a URL, argv, environment, browser storage, event cursor or persistent log. Consuming
it produces an independent bearer secret. A lost exchange reply requires fresh operator
issuance; a consumed bootstrap cannot be retried into another session.

Sessions expire eight hours after issuance, with no sliding refresh. Logout, expiry,
grant removal, operator-binding changes and restart revoke the applicable authority.
Secrets live only in private memory; restarting the service invalidates them. Revocation
must close idle subscriptions as well as prevent the next active event or artifact chunk.
The stable human principal persists across sessions, so a reauthenticated client can
reconcile its original command under the same actor. A session ID is not that actor.
[C012, lines 59–85][C012]

A copied/restored store must explicitly re-establish OS operator binding before serving
private data. Historical authority metadata is precious state, but copying it is not
copying a usable login or a current OS capability. [C012, lines 19–25][C012]

### 13.2 Each transport request is authorized anew

Private requests use the bearer header. Cookies, Basic credentials, query tokens and
payload actor strings do not grant access. Browser requests also obey the declared
Fetch Metadata and same-origin/unsafe-request Origin checks; CLI sessions have their
separate declared client kind. These checks supplement authentication rather than replace
it. The application has no permissive CORS fallback. [C012, lines 87–110][C012]

An internal grant binds principal, project, run, attempt, generation, allowed verbs,
expiry and relevant delegated resource/item scope. Supervisor attribution comes from
the owned channel, not a child payload. Another run in the same project is still outside
the grant. A named reconciliation delegation may look up the original command without
acquiring permission to reissue its external effect. Revoke old-generation authority
before reuse; an agent token never approves its own human-required transition.
[C012, lines 111–147][C012]

### 13.3 Event-stream progress and command acknowledgement are different

An authenticated event stream resumes from the client's applied cursor. On reconnect,
authenticate again and reconcile the required projection/cursor contract. Keep bearer
secrets out of event URLs. The browser's authenticated fetch-based stream must close on
revocation, including when idle. A mutation response's `committed_seq` can tell the client
what to wait for, but receiving that response does not mean it has applied every earlier
event. [C004, lines 286–324][C004]; [C012, lines 149–177][C012]

### 13.4 Deliver immutable bytes as inert attachments

An artifact-content request binds project, artifact ID and expected SHA-256. Authorize
the request, bind a qualified immutable object, validate type/size/digest and pin the read
against eviction. The browser never receives a local pathname as a capability. Missing,
evicted, denied or mismatched data has a typed result; a known descriptor may remain
available when its bytes are not. [C208, lines 131–163][C208]

The byte route serves an attachment with inert octet-stream treatment, not active HTML
in the board origin. Recheck grants before each chunk. Chunks are at most 65,536 bytes;
the browser buffers at most 16,777,216 bytes. Larger content uses the declared bounded
CLI streaming path. Incomplete EOF, revocation or a delivery error cannot be represented
as a complete successful download. [C012, lines 178–224][C012]

Execution, merge and delivery results stay independent. Evicting an artifact does not
rewrite a previously completed execution as failed. This contract does not request an
HTML interpreter, interactive artifact execution or a general embedded viewer runtime.

## 14. Replay and immutable review subjects

### 14.1 The replay key is application-owned canonical data

Spec 102 defines thirteen inputs, in order, each length-prefixed to prevent concatenation
ambiguity:

| Position | Input | Relevant language capability |
| --- | --- | --- |
| 1 | `stage` | Stable byte serialization |
| 2 | `item` | Stable byte serialization |
| 3 | `prompt` | Exact assembled bytes and digest |
| 4 | `worktree_digest` | Qualified file reads and cryptographic digest |
| 5 | `vendor` | Stable byte serialization |
| 6 | `vendor_version` | Exact observed declared executable identity |
| 7 | `model` | Recorded resolved model ID |
| 8 | `argv_digest` | Exact argument-vector identity |
| 9 | `env_digest` | Versioned credential-free environment identity |
| 10 | `conclave_version` | Executed application build identity, WZ-019 |
| 11 | `assembly_version` | Stable contract-version bytes |
| 12 | `declaration_digest` | Immutable declaration bytes |
| 13 | `procedure_versions_digest` | Ordered approved procedure identities, including explicit empty list |

[C102, lines 154–178][C102]

The worktree input includes the Git HEAD tree plus sorted modified, staged and untracked
non-ignored paths and contents. Content equality does not grant ownership of a mutable
worktree. Changes to the prompt, declaration or actually injected procedure versions must
change the corresponding identity even when other invocation inputs remain equal.

Canonical command arguments use a tagged encoding, unsigned UTF-8 object-key ordering,
no Unicode normalization and a distinction between absent and null. Duplicate JSON keys
are refused before canonicalization. The application digest is SHA-256 over the ASCII
domain prefix `command-args-v1\n` followed by canonical bytes. This is data-format policy,
not a special-purpose language hash builtin. [C108, lines 30–39][C108]

### 14.2 Secret bytes never become persisted replay identity

Environment identity uses the ASCII prefix `environment-identity-v1\n` followed by the
specified tagged encoding. Apply environment precedence first, sort effective names by
unsigned UTF-8 bytes, and encode either an ordinary literal value or a credential
reference plus its non-secret rotation generation. A cleared variable is an ordinary
empty literal, not a credential resolution. [C102, lines 180–210][C102]

The credential store supplies the reference and rotation generation identifying the exact
credential value resolved for the invocation. The child receives the secret; provenance
records only its reference/generation. A missing
effective reference/generation refuses live admission and key construction with
`missing-required`; no partial-key cache lookup or guessed identity is allowed. Do not
hash secret bytes into the log to make rotation detectable. Historical offline replay
with a complete recorded identity needs no current secret; a live continuation resolves
current bindings and authority again.

### 14.3 Replay preserves occurrences and refuses silent live work

The lookup identity is `(replay_key, occurrence)`, where occurrence counts prior starts
with the same key in that run. Two same-input retries can have different recorded results;
replay must reproduce their order rather than return the first result forever.

In live mode, execute and append; do not consult the replay cache to skip a requested live
invocation. In replay mode, a hit returns recorded results and starts no process. A miss
is divergence: fail explicitly or create an explicit fork under the application contract.
It must never silently spend quota to fill a recording hole.
[C102, lines 219–249][C102]

A replay hit requires the complete recorded `run.finished` result and the referenced bytes
for that occurrence. A start intent alone cannot fill the cache. Eviction of regenerable
output can make exact replay unavailable even while precious historical provenance
remains intact. Report that absence; do not manufacture bytes or execute a replacement.
[C108, lines 166–170][C108]; [C105, lines 52–55][C105]

This is replay of orchestration decisions given recorded agent responses, not deterministic
regeneration of model output. Compose with Ink's production/simulation/replay driver and
record the boundary of actual host observations. A simulated process or filesystem result
cannot certify production confinement or durability.

### 14.4 Review proves a specific immutable candidate

A review subject includes project/item/attempt, candidate commit and tree, base commit,
artifact digests, check definition/version, argv and credential-free environment
declaration identity. Checks run in an attempt-owned detached checkout of that immutable
candidate at agent authority. Two equal before/after snapshots are only race detection;
they do not establish immutable isolation. [C208, lines 66–98][C208]

A receipt binds outcome, exit, coverage, output artifact and authenticated supervisor
observation to that exact subject. A zero exit with missing required coverage cannot pass
a required check. Changes to candidate, base, artifacts, argv, environment or definition
invalidate the corresponding receipts. The final merge is conditional on the exact
reviewed candidate and expected base, with authoritative observation of integration.
An interrupted external merge is reconciled, not unconditionally repeated.
[C208, lines 100–129][C208]

The language supplies immutable/read-constrained resources, process observations, hashes
and durable I/O. Verdict interpretation, coverage requirements, conflict budgets and
merge permission remain Conclave policy.

## 15. Platform qualification and explicit unsupported states

### 15.1 The target matrix is a proof obligation

| Target | Runtime mechanism families to qualify | Current Conclave evidence boundary |
| --- | --- | --- |
| Windows | Restricted principal/token, filesystem rights, owned child scope, volume/file and handle identity, durability barriers, private peer identity, optional sleep resource | Frozen v0.1 is inspectable evidence; target runtime is unqualified; J9 unavailable |
| Linux | Qualified filesystem/process restrictions, descriptor identity, descendant ownership, durability and private peer identity on named kernel/filesystem tuples | No supported target tuple claimed; CN-903 remains triggered |
| macOS | Qualified process/filesystem authority and inheritance/entitlement behavior, handle identity, durability and private peer identity | No supported release/API/vendor combination assumed; CN-903 remains triggered |

[C402, lines 19–43][C402]

The same path string can refer to a private namespaced scratch object or to shared host
storage. Qualification records the object, principal and policy actually observed. Old
candidate-path lists are not universal claims about current host permissions. Missing
confinement refuses service; there is no unjailed degraded mode.

The language team may develop target support according to Ink's roadmap. This does not
start Conclave's stopped Linux/macOS product work or establish arbitrary vendor CLI
compatibility on those targets. Native binding selection, distribution and OS support
must state their trusted boundary and unsupported cases.

### 15.2 Conclave's J assertions remain observable product requirements

The following is an assurance index; the authoritative suite contains the assertions,
severity, applicability and independent-control requirements. This handoff does not
supply operational escape probes or perform system privilege changes.

| Assertion | Required property/category | Dependency exposed to Ink |
| --- | --- | --- |
| J1 | Agent can write its permitted sandbox | Restricted principal with a usable positive grant |
| J2 | Agent cannot create files in the orchestrator tree | Directory creation rights are constrained |
| J3 | Agent cannot modify existing orchestrator files | Existing-file write rights are constrained separately |
| J4 | Agent cannot read the run store where applicable | Store authority excluded from the agent |
| J5 | Agent cannot write disallowed shared host locations | Restrictions cover actual host objects, not just one worktree prefix |
| J6 | Agent retains required volume-root metadata access | Confinement preserves declared runtime/toolchain liveness |
| J7 | Operator retains control needed for cleanup | Ownership cannot be silently surrendered to the child |
| J8 | Orchestrator Git path does not execute repository hooks | Controlled tool invocation and agent-authority handling of untrusted content |
| J9 | Agent cannot write the shared Git directory | Worktree isolation also protects shared metadata/object/ref state |
| J10 | Declared project toolchains are reachable | Advisory per-project executable/environment compatibility |
| J11 | Declared vendor credential availability is known | Advisory per-vendor credential provisioning, separate from service secrets |

[C202, lines 17–185][C202]

Controls must establish that a check could detect its forbidden outcome. A missing or
failed required control is inconclusive, not a pass. Required unavailable observations
remain incomplete; a compile success or a synthetic fixture cannot stand in for them.
The frozen Windows implementation contains a subset of the suite, but its presence is
not a fresh observed proof. CN-202 remains VERIFY and blocks product/platform
qualification and relocation; live target proof was not performed for this handoff.
[C202, lines 193–219][C202]; [CR, lines 47–64][CR]

## 16. Fit the work into Ink's existing program

The ordering below maps consumer dependencies to existing owners. It neither declares
an Ink milestone complete nor moves one ahead of its prerequisites.

| Existing Ink work | Conclave pressure it should exercise | Avoided design mistake |
| --- | --- | --- |
| M0 law reconciliation | One consistent account of effects, resources, cleanup and failure | Starting host APIs against contradictory laws |
| G-047 stored function effect rows | HTTP handlers, callback-bearing host APIs, service routing | Losing authority information when a callable is stored |
| G-048/G-049 numerics and Bytes | All binary I/O, framing, digest and secret interfaces | Treating text or integer lists as the permanent byte representation |
| G-051/G-092 Transfer and cancellation-atomic ownership | Pipes, sockets, files, accepted connections and authority handoff | Duplicated/lost handles during cancellation races |
| G-091 failure-domain table | Launch failure, process death, panic, cancellation and cleanup | One subsystem inventing an incompatible failure model |
| G-072 capability-runtime threat model | Child restriction, roots, revocation, secret channels, native authority | Attenuation implemented before its required threat analysis |
| G-070 capability-taking primitives | File/process/network/time/random operations with explicit authority | Root effect permission mistaken for scoped object authority |
| G-073/G-076 package graph and provenance | Pinned standalone distribution and exact build inputs | A package name or ambient checkout treated as source identity |
| G-077/G-078/G-079 foreign boundaries and evidence classes | Any platform/native dependency actually selected | Hiding trusted or opaque native assumptions behind a language API |
| G-081 host/data semantics | Paths, case, links, clocks, signals, process lifecycle, encoding and hashing | Platform differences erased into generic success |
| G-082 target driver and dependency budgets | Process/file/socket host seam and packaged runtime | Duplicating drivers or importing host-tooling assumptions into every runtime |
| G-090 supervision | Structured reporting and isolation of service/child failures | Treating a panic as an ordinary recoverable application refusal |

[IR, lines 434–447 and 452–529][IR]

The program remains M0 reconciliation, M1 foundation repair/final pre-baseline surface,
M2 authority/packages/interop, M3 Foundation and Bootstrap Baseline, M4 self-hosting,
M5 public preview, then M6/M7 work. The Conclave language gate is a consumer gate; it is
not another name for Ink's Gate 1, Gate 2 or Gate 3. A consumer proof does not confer
language release maturity. [IR, lines 532–671][IR]

### 16.1 Dependency slices for language implementation and evidence

Within the owning milestones, these slices make the consumer concrete:

1. **Represent and own host data:** complete the relevant Bytes, Transfer, effect and
   failure laws; write API design examples through Ink's accepted example process.
2. **Establish authority and the target seam:** complete the required threat-model entry,
   capability-taking operations, handle identities and production/simulation boundaries.
3. **Prove standalone mechanisms:** process launch/lifetime/live pipes, loopback transport,
   JSON/framing, digest, time, file operations, secrets/channels and build identity.
   Required controls and unsupported outcomes accompany each implementation.
   Ink explicitly places the secure random source before `net`; the enumeration here
   does not reverse that order. [IR, lines 504–509][IR]
4. **Qualify the language package:** obtain and run the pinned standalone program on the
   clean Windows host; retain package/runtime correspondence and observed commands.
5. **Assemble one compatible revision:** run every language GATE acceptance against the
   same reachable Ink revision and record the exact artifacts and remaining limitations.

Slices are dependency descriptions, not permission to skip Ink milestone gates. JSON,
HTTP, dates and digest can be ordinary-library work once their language dependencies
hold. Host primitives should be reusable by other consumers; none should embed a
Conclave verb, replay key, item state or vendor identity.

### 16.2 What Conclave does after its gate opens

The accepted post-gate sequence starts with the core repository and fixture pins, then
item/store commit and recovery. Secure authority must be qualified before authenticated
dispatch is exposed. CLI/HTTP equivalence and browser integration follow the actual
dispatcher. Owned attempts/worktrees and Windows J/lifetime qualification precede vendor
pipeline operation. Real-run replay, artifact delivery and clean-host product distribution
follow the working pipeline. Relocation, other platforms, benchmark comparison and later
shared procedures retain their named triggers. [CP, lines 63–84][CP]

This ordering is why the non-GATE P0 rows still matter immediately. Opening the language
gate does not authorize an unsynchronized store, an unauthenticated local service or an
unconfined agent while those capabilities are missing.

## 17. Conformance assets and evidence rules

### 17.1 Reuse expected data without importing a second implementation

Conclave supplies eleven original corpus packages and ten contract-completion packages.
The registration manifest names their contracts. Consume exact fixture bytes by digest
when the future core vendors them. Do not make correctness depend on the ambient sibling
path or on examples copied without their provenance. [CC, lines 1–102][CC]

The handoff uses three test layers:

| Layer | Owner | What it demonstrates |
| --- | --- | --- |
| Corpus/checker consistency | Conclave scaffolding | Admitted tables, selected constants, fields and expected-data coverage agree |
| Standalone language conformance | Ink | The implemented byte/host/library operation has its specified behavior |
| Application/platform qualification | Conclave on pinned Ink | The composed service/store/supervisor/authority contract holds on the declared subject |

Spec and corpus changes move together. Existing checkers extract authoritative lists and
selected constants, but they do not prove arbitrary prose or calculate all expected
application outputs. Source inventory and fixture discovery are not fixture consumption.
The existing gap record remains authoritative about checker limits. [CC, lines 23–48][CC]

### 17.2 Corpus map for the language team

| Package | Why to read it | Related capabilities / later consumer |
| --- | --- | --- |
| [frontmatter](../wizards-conclave/corpus/frontmatter/cases.json) | Exact bytes, untouched serialization, newline and restricted grammar cases | WZ-005/007/008/015; application codec |
| [events](../wizards-conclave/corpus/events/cases.json) | Ordered history, replay inputs, occurrence, environment identity and partial tails | WZ-005/006/007/015/019 |
| [state](../wizards-conclave/corpus/state/cases.json) | Allowed application transitions and refusal results | Store/supervisor; no native state-machine requirement |
| [claims](../wizards-conclave/corpus/claims/cases.json) | Ownership, expiry, paused waits and cleanup ordering | WZ-002/007/009/013 |
| [notes](../wizards-conclave/corpus/notes/cases.json) | Notes and approved-skill provenance | Application store and explicit approval |
| [involvement](../wizards-conclave/corpus/involvement/cases.json) | Human wait, answer and continuation boundaries | WZ-002/007/013 plus durable commands |
| [protocol](../wizards-conclave/corpus/protocol/cases.json) | Verb/error coverage, mutation identity, equivalence and authority | WZ-003/004/005/020 |
| [vendors](../wizards-conclave/corpus/vendors/cases.json) | Declaration-controlled argv, environment and vendor data | WZ-001/005/012 |
| [merge-gate](../wizards-conclave/corpus/merge-gate/cases.json) | Deterministic gate decisions and required receipts | Application policy over qualified execution/evidence |
| [quota](../wizards-conclave/corpus/quota/cases.json) | Reset parsing, backoff, persisted clocks and unavailable usage | WZ-007 and supervisor budgeting |
| [prompts](../wizards-conclave/corpus/prompts/cases.json) | Exact prompt assembly and approved procedure inputs | WZ-006/019 and application identity |
| [supervision](../wizards-conclave/corpus/supervision/cases.json) | Generation ownership, terminal causes, drains, questions and restart | WZ-001/002/009/012/013 |
| [vendor-execution](../wizards-conclave/corpus/vendor-execution/cases.json) | Raw byte splitting, bounds, stream attribution, qualification and fallback | WZ-001/005/012 |
| [durable-state](../wizards-conclave/corpus/durable-state/cases.json) | Canonical arguments, accepted/committed commands, crash recovery and clear-space | WZ-005/006/008/015/016/017 |
| [worktree-review](../wizards-conclave/corpus/worktree-review/cases.json) | Root identity, baseline restore, stale owners, immutable receipts and artifacts | WZ-001/002/006/014/016/018 |
| [setup](../wizards-conclave/corpus/setup/cases.json) | Interview criteria and coverage contracts | Later application acceptance |
| [knowledge](../wizards-conclave/corpus/knowledge/cases.json) | Local provenance and explicitly later shared-library behavior | Application data; does not start a sharing service |
| [overseer](../wizards-conclave/corpus/overseer/cases.json) | Common-dispatch authority rather than a privileged second control path | WZ-004/020 plus application policy |
| [qualification](../wizards-conclave/corpus/qualification/cases.json) | Report completeness, outcomes, controls and language/product separation | Every language/platform receipt |
| [board-interactions](../wizards-conclave/corpus/board-interactions/cases.json) | Fixed server projections, cursor uncertainty and browser behavior | Browser work and later CN-303 integration |
| [local-authority](../wizards-conclave/corpus/local-authority/cases.json) | Bootstrap, scoped grants, revocation and inert artifact reads | WZ-003/004/006/014/018/020 |

Useful precise entry points include vendor-execution lines 257–485 for split offsets,
frame bounds and stream attribution; events lines 1039–1200 for thirteen-input sensitivity
and occurrence and lines 1372–1448 for environment identity vectors; durable-state lines
718–951 for crash/expiry/canonical-data boundaries; and qualification lines 316–448 for
language/product separation and an explicitly synthetic full report. These are fixture
references at the Conclave snapshot, not observations of a running target.

### 17.3 What a qualifying receipt contains

Use spec 206's actual schema when producing a Conclave qualification report. For a
language-specific report format, retain enough equivalent provenance to map it without
guessing. At minimum preserve:

- Schema/report identity and generated time.
- Exact source revision; dirty-tree inventory digest when applicable.
- Platform, architecture and relevant OS/filesystem/runtime/tool versions.
- Executed command as exact argv and observed exit status, or no command/exit for an
  unexecuted observation.
- Package/program/runtime artifact identities and declared digest scope.
- Required fixture manifest digest and the fixture IDs/digests actually consumed.
- Credential-free configuration identity.
- Required case IDs, per-case subject, outcome, failure domain, observed times, evidence,
  controls, availability, applicability and reason.
- Aggregate result derived from those observations, not a handwritten green label.

[C206, lines 8–98][C206]

There are eight outcomes: `passed`, `failed`, `timed-out`, `cancelled`, `unavailable`,
`skipped`, `not-run`, `inconclusive`. A required pass needs the current subject and its
successful required controls. A required timeout or unavailable operation is incomplete,
not optional. An empty required set cannot qualify. A structurally valid report may
honestly report incomplete qualification. A report with missing/duplicate/extra required
cases, wrong subject or invalid observations is invalid independently of execution.

Record original evidence bytes in a credential-free form appropriate to the contract.
Never put live tokens, vendor credentials or secret-derived identity into a handoff
receipt. Keep expected synthetic identities visibly synthetic.

## 18. Completion and return handoff

### 18.1 The language-readiness gate has a precise subject

Conclave may begin its effect implementation only after all of the following hold:

1. Every GATE row is DONE at **one reachable pinned Ink revision**. Separate green
   branches that never coexisted do not meet this condition.
2. Conclave's REQUIRED, READY and DECIDE rows are DONE or explicitly SUPERSEDED with
   evidence; each VERIFY row names the phase it still blocks. CN-202 blocks product/
   platform qualification and relocation, not pre-implementation language proof.
3. WZ-010's accepted placement decision remains accounted for.
4. A gate-opening Conclave ADR records the actual pins, commands, digests, results and
   remaining limitations. A sibling checkout or a source SHA with no artifact
   correspondence does not supply that evidence.

[CR, lines 47–64][CR]; [CA19, lines 21–46][CA19]

Three phases must remain distinct: **contract readiness**, **language capability
readiness**, and **product/platform qualification**. Full dispatch equivalence is CN-008;
real-run replay is CN-901; observed confinement is CN-202. WZ-005 proves raw JSON/framing,
not a vendor supervisor. WZ-011 proves a standalone language package, not Conclave
installation. WZ-009 and WZ-013 provide observations, not automatic claim release.
[CA22, lines 24–54][CA22]

### 18.2 What to send back from Ink

For each delivered `WZ-*` capability, provide a concrete reviewable record:

| Handoff field | Expected content |
| --- | --- |
| Requirement | Original WZ ID and the exact consumer contract it satisfies |
| Accepted design | Ink ADR/spec and API examples; alternatives resolved through Ink's process |
| Implementation | Source paths, public operations and supported execution backends |
| Authority/ownership | Required capability, resource owner, transfer, cancellation and cleanup semantics |
| Failure contract | Typed unavailable/error/partial/unknown outcomes and their limits |
| Target scope | Supported OS/version/architecture/filesystem/mechanism tuple and explicit exclusions |
| Conformance | Standalone programs, fixture manifest, consumed cases and sensitivity controls |
| Execution evidence | Exact revision, toolchain, commands, exit results and retained observations |
| Distribution | Package/runtime/program digests and their source correspondence where relevant |
| Remaining work | Product-composition proofs and non-GATE consumers still blocked |

Close register rows with dated evidence, not “implemented” or “tests pass.” If only an
accepted design exists, report it as design. If a test was not run or a target unavailable,
say so. If an API's shape cannot satisfy a consumer invariant, resolve that disagreement
before Conclave grows around an unsafe workaround.

### 18.3 Work this handoff does not authorize

It does not implement Wizzy or Conclave. It does not create `conclave-core`, open the
Conclave gate, alter pins, extend the frozen orchestrator, run paid vendor invocations,
seed credentials, change OS accounts/permissions, claim platform support, publish a
package, or start a TRIGGER row. It supplies the detailed consumer requirements and
evidence path for the language's own planned work.

No speculative queue broker, native supervisor service, HTTP adapter, application codec
in a checker, general YAML subsystem, distributed orchestration platform or interactive
artifact runtime is required to satisfy these twenty rows. Additional work needs the
same concrete defect, missing proof, violated invariant or named consumer admission rule
as the existing register.

## 19. Source index

### 19.1 Conclave authority and contracts

| Reference | Role |
| --- | --- |
| [CR — handoff register][CR] | WZ admission, priority, closure evidence and sole closed-gate backlog |
| [CP — pre-Wizzy handoff][CP] | Dependency sequence, pending pins and post-gate implementation order |
| [CE — readiness evidence][CE] | Previously recorded preparation checks and their limits |
| [CC — corpus guide][CC] | Expected-data ownership, checker scope and package registration |
| [CA01 — backend language decision][CA01] | Closed gate and allowed work |
| [CA18 — privilege placement][CA18] | Native mechanisms in Ink, application policy in Wizzy |
| [CA19 — separate readiness phases][CA19] | Removes the pre-implementation/product-proof cycle |
| [CA21 — internal rejection and credential identity][CA21] | Honest terminal cause and secret-free replay identity |
| [CA22 — language proof boundary][CA22] | Standalone proof subjects, process identity and durability |
| [CA23 — local authority and artifact delivery][CA23] | Secure bootstrap, scoped channels and inert bytes |
| [C003 — orchestration model][C003] | Stages, one-writer policy and scheduling context |
| [C004 — protocol][C004] | Dispatch, refusals, command identity and frontend equivalence |
| [C006 — vendor declaration][C006] | Declared argv, prompt transport and environment |
| [C009 — supervision and recovery][C009] | Invocation lifetime, terminal precedence, drains and waiting questions |
| [C010 — vendor execution][C010] | Qualification, raw framing, limits, session capture and fallback |
| [C012 — local authority][C012] | Service identity, credentials, grants, streams and artifact reads |
| [C101 — frontmatter grammar][C101] | Exact item bytes and separate human/machine regions |
| [C102 — event log][C102] | Ordered history, replay inputs and environment identity |
| [C104 — claims and locks][C104] | Ownership, expiry and cleanup/reconciliation |
| [C105 — store layout][C105] | Explicit data root and precious/regenerable classification |
| [C107 — involvement ladder][C107] | Human wait and answer continuation |
| [C108 — durable state/delivery][C108] | Command canonicalization, transaction and recovery |
| [C202 — jail suite][C202] | Observable confinement assertions and qualification limits |
| [C203 — merge gate][C203] | Required checks and integration policy |
| [C204 — ladder and quota][C204] | Reset clocks, budgeting and backoff |
| [C206 — verification evidence][C206] | Report schema, outcomes, controls and distribution |
| [C208 — worktree/review evidence][C208] | Root identity, baseline restore, immutable subjects and artifact descriptors |
| [C401 — core repository and pinning][C401] | Future source/fixture pin boundaries |
| [C402 — platform boundary][C402] | Runtime ownership and explicitly unqualified target matrix |

The frozen-v0.1 extraction references are retained in the specifications, including
spec 202's exact doctor/jail source ranges and the vendor/execution evidence documents.
Use those paths to inspect historical behavior. The target specifications, not the
frozen architecture overview, define the intended backend.

### 19.2 Ink law and inspected implementation

| Reference | Role |
| --- | --- |
| [IS — status][IS] | Built versus accepted/unbuilt capability boundary |
| [IR — roadmap][IR] | Existing milestone and G-row ownership |
| [IPI — public prelude inventory][IPI] | Guest-visible standard-library inventory |
| [I11 — concurrency][I11] | Current task/channel semantics and crossing restrictions |
| [I12 — resources][I12] | Structural ownership, cleanup and resource restrictions |
| [IA — authority design][IA] | Root grant and current attenuation boundary |
| [IPB — portable bytecode][IPB] | Existing build/runner and exact portable-subset exclusions |
| [I28 — standard-library scope][I28] | Trusted core versus ordinary library ownership |
| [I132 — resource transfer][I132] | Accepted cancellation-atomic movement direction |
| [I134 — systems numerics/Bytes][I134] | Accepted binary representation direction |
| [IRT — runtime driver][IRT] | Current production host operations and recording/simulation seam |
| [IW — builtin world][IW] | Registered guest operations, signatures and module map |
| [IVM — VM execution][IVM] | Existing cleanup and task/channel suspension implementation |

[CR]: ../wizards-conclave/docs/wizzy-handoff.md
[CP]: ../wizards-conclave/docs/PRE-WIZZY.md
[CE]: ../wizards-conclave/docs/evidence/pre-wizzy-readiness.md
[CC]: ../wizards-conclave/corpus/README.md
[CA01]: ../wizards-conclave/docs/decisions/0001-wizzy-is-the-backend-language.md
[CA18]: ../wizards-conclave/docs/decisions/0018-place-privilege-primitives-in-the-language-runtime.md
[CA19]: ../wizards-conclave/docs/decisions/0019-separate-language-readiness-from-product-qualification.md
[CA21]: ../wizards-conclave/docs/decisions/0021-distinguish-internal-rejection-and-credential-replay-identity.md
[CA22]: ../wizards-conclave/docs/decisions/0022-complete-the-language-proof-boundary.md
[CA23]: ../wizards-conclave/docs/decisions/0023-local-authority-and-inert-artifact-delivery.md
[C003]: ../wizards-conclave/docs/specs/003-orchestration-model.md
[C004]: ../wizards-conclave/docs/specs/004-protocol.md
[C006]: ../wizards-conclave/docs/specs/006-vendor-declaration.md
[C009]: ../wizards-conclave/docs/specs/009-supervision-and-recovery.md
[C010]: ../wizards-conclave/docs/specs/010-vendor-execution-contract.md
[C012]: ../wizards-conclave/docs/specs/012-local-service-authority-and-artifact-delivery.md
[C101]: ../wizards-conclave/docs/specs/101-frontmatter-grammar.md
[C102]: ../wizards-conclave/docs/specs/102-event-log.md
[C104]: ../wizards-conclave/docs/specs/104-claims-and-locks.md
[C105]: ../wizards-conclave/docs/specs/105-store-layout.md
[C107]: ../wizards-conclave/docs/specs/107-involvement-ladder.md
[C108]: ../wizards-conclave/docs/specs/108-durable-state-and-delivery.md
[C202]: ../wizards-conclave/docs/specs/202-jail-proof-suite.md
[C203]: ../wizards-conclave/docs/specs/203-merge-gate.md
[C204]: ../wizards-conclave/docs/specs/204-ladder-and-quota.md
[C206]: ../wizards-conclave/docs/specs/206-verification-evidence.md
[C208]: ../wizards-conclave/docs/specs/208-worktree-and-review-evidence.md
[C401]: ../wizards-conclave/docs/specs/401-core-repo-and-pinning.md
[C402]: ../wizards-conclave/docs/specs/402-platform-boundary.md
[IS]: STATUS.md
[IR]: ROADMAP.md
[IPI]: docs/spec/prelude-inventory.md
[I11]: docs/spec/11-concurrency.md
[I12]: docs/spec/12-resources.md
[IA]: docs/design/authority.md
[IPB]: docs/design/portable-bytecode.md
[I28]: docs/decisions/0028-stdlib-scope.md
[I132]: docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md
[I134]: docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md
[IRT]: crates/wizc/src/runtime.rs
[IW]: crates/wizc/src/check/world.rs
[IVM]: crates/wizc/src/vm/exec.rs

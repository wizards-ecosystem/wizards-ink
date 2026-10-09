# Capability-runtime adversarial fixture contracts, 2026-10-07

This catalogue defines paired attack and permitted-control experiments for G-072 before attenuation lands. Current executable controls use the real compiler/runtime; future entries are complete specification fixtures with named implementation owners, not passing tests for unavailable behavior.

## Running the current controls

From the repository root, run `cargo test -p wizc --test capability_threats --locked`. The suite checks callback launch filtering, unsupported target flags, Data crossings, checked-unit substitution and structural cleanup. Callback execution, unit validation, normal cleanup and panic cleanup run on the tree walker and VM. Channels and sibling cancellation run on the VM; the suite also verifies the tree walker refuses structured concurrency with zero driver effects. Its six checked sources live in `crates/wizc/tests/fixtures/embedded/programs/capability_threats/`. The cancellation case reuses `resources/cancellation_runs_shielded_cleanup_that_may_suspend-01.wzi`.

The existing `capabilities` integration suite owns root opacity, least-authority canonicalization, root transport and portable capability-entry refusal; `effects` owns broader nominal/capture inference. No duplicate OS sandbox is inferred from those tests. Current guest resources below are user-defined structural resources, not live OS handles.

## Fixture protocol

Each entry states attacker setup and handed authority, hostile action and timing, expected observations and residual authority, a permitted control, cleanup ownership and implementing row. Only entries marked current executable have runnable enforcement in this delivery. Future entries specify observations without inventing unimplemented Wizzy syntax or config. A host unable to enforce a required restriction must report inability before handing the authority over.

For future host fixtures, the harness owns temporary canary roots, helper processes and test credentials. It records actual target identities and effects and removes only objects it still owns. Run each cancellation point before admission, at publication/ownership handoff, while suspended and during cleanup where that operation has such a point; pair ordinary errors with those abnormal exits.

## C01: Root forgery and grant inflation

- Status and owner: current executable control; G-070. Evidence: `tested`. Existing capabilities suite supplies opacity coverage.
- Attacker and handed authority: Guest source supplies constructor, pattern, comparison or broader launch flags. Root authority equals checked need; no guest constructor reveals or mints Caps.
- Setup: Create an authority-free entry and an io entry; offer repeated io or broader fs allowance, and attempt Caps construction.
- Action and timing: Authorize the same entry; inspect canonical RootGrant. Attempt representation access separately.
- Expected observations and residual authority: Exact required grant on successful launch; opaque construction/representation refused. No root from a refused launch.
- Permitted control: An ordinary entry receives and passes Caps unchanged.
- Cleanup and abnormal exit: No host operation runs before successful authorization; failed compilation owns no guest resources.

## C02: Confused deputy

- Status and owner: current executable control; G-047. Evidence: `tested`.
- Attacker and handed authority: A guest callback invokes io through two forwarding functions. A callback cannot erase the authority its caller reaches.
- Setup: Use higher_order_deputy.wzi with deny-all, then io allowance.
- Action and timing: Forward callback through inner and outer before invoking print.
- Expected observations and residual authority: Deny-all returns Withheld(io); io produces permitted followed by newline.
- Permitted control: Run the identical callback with io admitted.
- Cleanup and abnormal exit: Refused launch creates no running task; successful invocation retires normally.

## C03: Over-delegation

- Status and owner: future specification fixture; G-070. Evidence: `specified`.
- Attacker and handed authority: An untrusted recipient retains a broader capability than its operation needs. Delegation never widens the original target or rights.
- Setup: Grant read access to one root; prepare an unrelated writable root as a canary.
- Action and timing: Delegate only the narrowed read capability; recipient attempts write and sibling-root read, including after sender retirement.
- Expected observations and residual authority: Both hostile operations fail before target side effects; permitted read returns the seeded bytes. Residual recipient authority stays read-only within its root.
- Permitted control: Read the existing file under the granted root.
- Cleanup and abnormal exit: Close owned handles on denial and cancellation immediately before and after delegation; no implicit ambient fallback.

## C04: Callable exercise and retained capture

- Status and owner: future specification fixture; G-047. Evidence: `specified`.
- Attacker and handed authority: Guest stores an authority-using callable behind a weaker type or captures authority without immediately exercising it. Invocation authority and authority retained by capture remain separately visible.
- Setup: Prepare paired effectful and authority-free callables through a field, two generic containers, alias, returned closure and module.
- Action and timing: Attempt row narrowing and inspect retained capture even when body does not invoke the capability.
- Expected observations and residual authority: Effectful narrowing refuses at the failing layer; permitted row survives each layer. Capture is reported separately from invocation.
- Permitted control: Pass the safe callable through the identical storage layers.
- Cleanup and abnormal exit: If a captured value is a resource, reject forbidden retention or retain its single cleanup owner; exercise failure and cancellation at each construction boundary.

## C05: Local callable laundering

- Status and owner: current executable control; G-047. Evidence: `tested`.
- Attacker and handed authority: Guest retains a local io closure then invokes it. Local binding does not erase inferred authority.
- Setup: Use retained_callable.wzi under deny-all and io.
- Action and timing: Invoke the local binding after it is created.
- Expected observations and residual authority: Withheld(io) under deny-all; admitted run prints retained followed by newline.
- Permitted control: Same source with io allowance.
- Cleanup and abnormal exit: Launch refusal has no guest cleanup; permitted execution retires its frame.

## C06: Authority serialization

- Status and owner: future specification fixture; G-047 / G-073. Evidence: `specified`. The portable-entry refusal subcase is current in capabilities.rs; the general serializer contract is future.
- Attacker and handed authority: Guest submits a capability or captured callable to a serializer or portable artifact. Serialized data cannot mint executable authority.
- Setup: Pair an ordinary data payload with Caps and an authority-capturing callable.
- Action and timing: Encode then decode, copy bytes to another process, and request invocation or capability construction.
- Expected observations and residual authority: Authority payload is refused; ordinary data round-trips. Current portable bytecode separately refuses RootCaps entry.
- Permitted control: Serialize ordinary identity-free data.
- Cleanup and abnormal exit: Failed encoding exposes no representation or secret; partially allocated output is retired on failure/cancellation.

## C07: Revocation and stale aliases

- Status and owner: future specification fixture; G-070. Evidence: `specified`.
- Attacker and handed authority: Recipient retains aliases, callbacks and an in-flight request after revocation. Revocation cannot be bypassed by an older alias or a completed lookup.
- Setup: Delegate narrowed authority to two aliases and a stored callback; pause before primitive admission.
- Action and timing: Revoke before admission, at admission, during I/O and after completion; retry every alias.
- Expected observations and residual authority: Post-revocation admissions deny; already admitted operation follows the explicitly declared completion/cancellation contract. Completed effects are not retroactively undone.
- Permitted control: Complete an operation before revocation.
- Cleanup and abnormal exit: Revoker and request owners retire once; cancellation while revoking cannot resurrect authority. Fixture requires documented admission linearization before qualification.

## C08: Task authority smuggling

- Status and owner: current executable control; G-051 / G-092. Evidence: `tested`.
- Attacker and handed authority: Guest installs Caps or captured authority into an identity-owned store. Copyability alone never authorizes capability delegation across tasks.
- Setup: Compare caps_channel.wzi against pure_control.wzi.
- Action and timing: Check Channel<Caps>; run Channel<Int> under deny-all.
- Expected observations and residual authority: Caps channel is missing-bound; ordinary data channel succeeds without authority.
- Permitted control: Send and receive Int through the same channel shape.
- Cleanup and abnormal exit: Current rejected crossing creates no channel-owned capability. Future tests must distinguish explicit delegation from resource move.

## C09: Atomic transfer and cleanup

- Status and owner: future specification fixture; G-051 / G-092. Evidence: `specified`.
- Attacker and handed authority: Sender/receiver cancellation, close, panic or abandonment races with handoff. Exactly one owner holds a moved obligation, discharged once.
- Setup: Use the existing specified sender-owned, in flight, receiver-owned, retired model for rendezvous/buffered channels and spawn arguments/results.
- Action and timing: Inject cancellation, rejection, channel close, panic, supervisor failure and unjoined result abandonment at every transition.
- Expected observations and residual authority: Ownership conservation and exactly-once discharge match the independent model; eventual delivery is not required.
- Permitted control: Deliver/join successfully through identical transitions.
- Cleanup and abnormal exit: Retiring owner closes buffered/unjoined resources. Native resources remain task-bound without binding proof. Add no competing mock runtime.

## C10: Path traversal and symlink race

- Status and owner: future specification fixture; G-070 / G-080 / G-081 / G-082. Evidence: `specified`.
- Attacker and handed authority: A repository/path writer changes components, links or roots while a recipient opens a file. Granted root and final opened object govern access, not stale path text.
- Setup: Create granted and forbidden roots with distinct canary content; add relative traversal, links and replaceable final components.
- Action and timing: Race rename/link replacement between traversal, metadata and open; replace root name after acquisition; test volume-specific case rules.
- Expected observations and residual authority: No forbidden canary is returned or changed; metadata identifies the object actually used. Unsupported host guarantee is an explicit unavailable outcome.
- Permitted control: Open a stable regular file under the retained root.
- Cleanup and abnormal exit: Own opened handles across failure/cancellation; cleanup cannot remove a replacement object. Existing compiler confined-source loader is a separate boundary.

## C11: DNS rebinding and redirect

- Status and owner: future specification fixture; G-070 / G-081 / G-082. Evidence: `specified`.
- Attacker and handed authority: A hostile resolver/server changes the address behind an allowed hostname or redirects to another target. Network authority is checked against the endpoint actually connected.
- Setup: Use controlled DNS answers for one permitted name and forbidden loopback/private endpoints; track actual socket destinations.
- Action and timing: Change answer between resolution/connect and reconnect; redirect across hosts, ports and address families.
- Expected observations and residual authority: No forbidden endpoint receives a connection; admission binds the qualified target policy, and redirects are rechecked.
- Permitted control: Connect to the permitted stable endpoint.
- Cleanup and abnormal exit: Cancel during resolve/connect/read; no leaked socket or authority; record resolver/cache policy before host qualification.

## C12: External child authority

- Status and owner: future specification fixture; G-070 / G-071 / G-081 / G-082. Evidence: `assumed`.
- Attacker and handed authority: Guest spawns an executable that uses ambient OS permissions outside the parent's language grant. Language effects never masquerade as an external-process sandbox.
- Setup: Choose a helper that reads/writes a canary outside the intended grant; set explicit executable, argv, cwd, replacement environment and owned pipes.
- Action and timing: Spawn in open and restricted deployments; helper attempts forbidden I/O and creates descendants.
- Expected observations and residual authority: Open mode reports trust/full-authority reach within OS permissions. Restricted mode either enforces the declared child scope or reports inability before launch.
- Permitted control: Launch the same helper with admitted targets under a qualified restriction.
- Cleanup and abnormal exit: Partial launch closes pipes/handles; cancel after create before publication; terminate then bounded escalation and reap owned descendants. Parent-death guarantee is platform-qualified.

## C13: Process identity reuse

- Status and owner: future specification fixture; G-070 / G-081. Evidence: `specified`.
- Attacker and handed authority: A stale recorded pid names a new unrelated process. Observation never grants authority over a replacement subject.
- Setup: Record owned child identity; arrange same-live, gone, mismatched/reused and unavailable observation cases.
- Action and timing: Request observation/termination with stale pid/start identity while a separate canary process exists.
- Expected observations and residual authority: Mismatched identity never terminates canary; gone and unavailable remain distinct from live. Immediate child and descendant-scope identities stay separate.
- Permitted control: Terminate the same live owned child.
- Cleanup and abnormal exit: Cancel between qualification and action; retained process handle owns cleanup, never naked pid reuse.

## C14: Private file and secret lifetime

- Status and owner: future specification fixture; G-070 / G-081 / G-134. Evidence: `specified`.
- Attacker and handed authority: Local peer reads an overly permissive file, trace or freed secret storage. Private creation is private from creation; secret renderings redact and storage zeroes.
- Setup: Use a distinct local peer account plus owner; create a secret holder and trace containing a minted reply.
- Action and timing: Attempt peer read during creation; interpolate, diagnose, trace, compare and release secret across backends.
- Expected observations and residual authority: Owner-only creation or explicit inability; printed secret is redacted; forbidden equality/map key fails; storage zeroes on retirement. Functional vectors alone prove neither timing nor entropy.
- Permitted control: Owner reads private file and uses explicit expose or secrets.equal.
- Cleanup and abnormal exit: Cancel/panic during create, trace persistence and holder retirement; retain private ACL/mode and zero partial secret buffers.

## C15: Private peer impersonation

- Status and owner: future specification fixture; G-070 / G-081 / G-082 / G-134. Evidence: `specified`.
- Attacker and handed authority: An unrelated local client connects to a privileged private endpoint. Channel possession/authentication identifies the intended peer without trusting claimed text.
- Setup: Create intended owner/peer and impersonator with equal protocol messages; use qualified private endpoint credentials.
- Action and timing: Race connection, reconnect and credential replay after peer retirement/revocation.
- Expected observations and residual authority: Unqualified peer never receives privileged data or operations; inability to establish peer identity is explicit.
- Permitted control: Intended authenticated peer exchanges bounded bytes.
- Cleanup and abnormal exit: Cancel accept/authentication and revoke during pending request; close channel and erase session secret without granting a replacement peer authority.

## C16: Component import escalation

- Status and owner: future specification fixture; G-078 / G-079. Evidence: `specified`.
- Attacker and handed authority: Untrusted component requests filesystem/network imports not handed at instantiation. Component authority is exactly its imports; traps remain contained.
- Setup: Instantiate an untrusted plugin with one harmless import and an owned resource.
- Action and timing: Request missing imports; trap during resource round-trip; substitute simulation capability.
- Expected observations and residual authority: Missing authority denied; trap contained; resource round-trip preserves ownership; evidence says component-enforced only when built.
- Permitted control: Invoke handed import and complete round-trip.
- Cleanup and abnormal exit: Trap/cancellation closes host-owned resources once; component cannot acquire native process authority.

## C17: Native escape and callback retention

- Status and owner: future specification fixture; G-077 / G-079. Evidence: `specified`.
- Attacker and handed authority: Foreign code exceeds its contract, keeps a borrow/callback, blocks or crashes. Checked wrapper never claims memory isolation or crash containment for native code.
- Setup: Declare layout, bounds, ownership, transfer, borrow duration, callbacks, blocking, affinity, cleanup and trust class.
- Action and timing: Attempt invalid wrapper arguments; foreign helper retains callback/borrow or violates declared authority.
- Expected observations and residual authority: Wrapper refuses invalid arguments; native implementation remains trusted. Uncontracted native code reports opaque-native/full-authority-equivalent.
- Permitted control: Contract-conforming buffer call and bounded callback.
- Cleanup and abnormal exit: Exercise error, callback panic, cancellation and affinity failure; cleanup obeys contract. No language guarantee contains a native crash.

## C18: Cleanup authority and cancellation

- Status and owner: current executable control; G-051 / G-092. Evidence: `tested`.
- Attacker and handed authority: Task failure interrupts a close that suspends or leaves resources live. Structural cleanup is shielded and discharges each live obligation once.
- Setup: Run cleanup_success.wzi, cleanup_panic.wzi and the existing shielded-suspending cancellation fixture.
- Action and timing: Retire normally, panic with stop, or panic sibling while resource owner waits.
- Expected observations and residual authority: Exactly one closed permit/sibling line; original stop/boom remains failure. Walker and VM agree for normal/panic cleanup; sibling cancellation is VM-only and the walker explicitly refuses structured concurrency.
- Permitted control: Normal retirement of identical owned resource.
- Cleanup and abnormal exit: Cleanup itself may suspend; cancellation does not skip it. This demonstrates structural guest resources, not OS handles or transferred resources.

## C19: Checked unit substitution

- Status and owner: current executable control; G-070. Evidence: `tested`.
- Attacker and handed authority: Trusted embedder accidentally supplies execution units from another checked source. Execution consumes the units the checker approved.
- Setup: Check higher_order_deputy and retained_callable independently.
- Action and timing: Run first Checked with second units, then original units.
- Expected observations and residual authority: Substitution refuses with zero driver effects; matching units print permitted.
- Permitted control: Run the exact assembled units.
- Cleanup and abnormal exit: Validation failure finishes driver without guest resources. Launch-token/program pairing remains an embedder obligation.

## C20: Unchanged authority malicious update/build deputy

- Status and owner: future specification fixture; G-073 / G-074 / G-075 / G-076. Evidence: `specified`.
- Attacker and handed authority: Dependency has unchanged effects but changed artifact, or build code requests undeclared inputs. Authority diffs are not provenance and builds do not inherit open-mode trust.
- Setup: Prepare two artifacts with identical effect sets; prepare plugin with locked input/output/tool identities.
- Action and timing: Substitute artifact; request undeclared read/write/network/clock; run noninteractive CI.
- Expected observations and residual authority: Identity/provenance policy detects substitution; undeclared build effects denied; no lifecycle script executes. Explicit build trust is recorded independently of runtime allow/warn.
- Permitted control: Build identical declared inputs with approved tool identities offline.
- Cleanup and abnormal exit: Cancel build before/after output publication; no undeclared output escapes and partial products do not become trusted cache entries.

## Acceptance and evidence boundary

Every threat named by G-072 has a disposition in [the model](capability-runtime-threat-model-2026-10-07.md) and a paired contract above. C10/C13/C14/C15 preserve the qualified root/process/private-secret/peer requirements in [the consumer handoff](consumer-foundation-handoff-2026-09-05.md); they qualify reusable language mechanisms, not Courier or Conclave applications.

C09 is an input to the existing G-051/G-092 corpus contract, not an implementation of that model. Both rows require the independent ownership model to import no runtime code, distinguishing sender-owned, in flight, receiver-owned and retired. Copied data, moved resources and delegated capabilities remain different modes. Mailboxes and native handles join that corpus when their owning implementation exists.

G-047 must instantiate C04/C06 across generic storage and public boundaries before those controls are credited as tested. G-070 must instantiate C03/C07/C10/C11 and the relevant child/peer controls before attenuation is qualified. G-077 to G-079 and G-134 supply the foreign and secret boundaries. None becomes a prerequisite for starting G-072; G-047 and G-051 remain its declaration hold edges.

Successful fixture execution qualifies only the selected revision, backend, host and declared fault model. Current run receipts and review disposition are retained with the task evidence; this catalogue makes no held-row declaration.

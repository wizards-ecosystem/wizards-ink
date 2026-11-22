# ADR-0137: Call depth is a declared execution budget
- Amended by: [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) (a child's resource limit reaches its owner under FD-03, where a supervisor may apply policy)

- Status: accepted
- Date: 2026-09-05
- Extended by: [ADR-0223](0223-eight-corrections-close-the-security-audit.md) (a component call's fuel is a second execution budget, `component-fuel`)
- Authority: the owner accepted the complete [dated
  proposal](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-budget-2026-09-05.md), recorded separately from its
  original proposed status
- Supersedes in part: [ADR-0090](0090-integer-arithmetic-answers-on-request.md), only the
  fixed 4,000-call panic paragraph; numeric operations are unchanged
- Extends: [ADR-0082](0082-linearity-is-structural.md) (one unwind and cleanup admission),
  [ADR-0083](0083-one-runtime-driver.md) (typed execution outcome and replay identity),
  [ADR-0115](0115-portable-images-are-verified-and-budgeted.md) (host depth outcome only),
  and [ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) (FD-08 and
  child propagation, not supervision)

**Implementation status, 2026-09-05 follow-up:** the independent reference and transition
controls and combined Windows Rust gate pass. Current implementation, validation and
separate portable-depth evidence are recorded in the
[runtime record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md); platform qualification
and final integration remain open. Pending labels below belong to the accepted-law
checkpoint. This status update changes no decision below and declares no G-027, Foundation
or publication gate held.

## Problem

Call depth currently derives from different diagnostic or saved-frame counts at interpreter,
task and native boundaries. A fixed language panic obscures the host's declared execution
allowance. Inherited spawn ancestry reduces a child's allowance, and an implicitly admitted
close contributes diagnostic depth to later helper checks. Raising one constant would
preserve those differences. G-027 requires one observable admission contract and native
continuations that preserve it without borrowing a larger host stack.

## Program

An embedding application should be able to run the same ordinary program with the same
declared call allowance on the reference interpreter, VM, native tier, or simulation and
receive a typed limit result when the next call would exceed it. Existing accepted programs
already distinguish calls from other work: `examples/v0.1/fizzbuzz.wzi` makes sequential
calls from a loop; `examples/v0.1/inout.wzi` transfers a place for a call;
`examples/v0.2/concurrency.wzi` starts independent child thunks and joins them. These are
sources for the acceptance shapes below, not evidence that those programs require more than
4,000 calls. The existing native fallback, resource argument-cleanup, and cancellation
regressions identify the implementation transitions a replacement must preserve.

## Decision

The decision is **one immutable declared maximum of simultaneous guest calls per task,
default 65,536, with 65,536 as the portable supported minimum**. Interpret this as a minimum
supported *configuration*, not an unavoidable minimum allowance imposed on an embedding
host. The supported portable range is 0 through 65,536 inclusive. A host may deliberately
select a smaller limit, including zero to refuse entry. Implementations may support larger
declared limits, represented as `u32`; unsupported configurations are explicitly refused
before execution, never clamped. The default constructor is exactly the explicit 65,536
configuration. No implicit unlimited mode or environment-variable override is introduced.

This selects one number already present in `wizrt::ExecutionLimits::DEFAULT_MAX_FRAMES`. It
removes an unnecessary default-profile disagreement while avoiding a number derived from
native stack layout. This is a policy rationale, **not** a measurement that arbitrary bodies
at that depth fit in every host's memory. The portable promise is exact depth accounting
through at least that declared range; separately enforced allocation/register/output limits
and host allocation failure keep their existing classifications. Do not claim an aggregate
memory ceiling from call depth.


## Exact accounting

An execution owns its immutable `CallDepthLimit`. Each task owns one `CallDepth` state and
non-clonable admission permits associated with live semantic call owners. Diagnostics retain
their stack/spawn chain separately. Backend register frames and diagnostic entries do not
define the counter.

| Transition | Depth rule |
| --- | --- |
| `main`, one selected test block, one standalone host function entry | Reserve one guest call before body execution. Zero limit reports attempted depth 1 without running the refused entry body. Each selected test is a fresh execution. |
| Named function, UFCS call, function value, or closure invocation | After normal operand/default evaluation and argument ownership transfer, reserve exactly one call. At current depth `d`, accept iff `d < limit`; otherwise report attempted depth `u64(d) + 1`. The refused call has an argument-cleanup owner but no admitted permit and runs no body. |
| Return or abnormal exit | Release a successful permit exactly once when that semantic frame retires, after its required cleanup and existing return/writeback transition. Ordinary values held by the caller afterwards consume no call. Refused-call retirement does not decrement the counter. |
| Block, loop, loop back-edge, primitive/constructor, synthetic default/constant evaluator | No guest-call permit. A real guest function called by an expression would obey the ordinary call rule. Current constant/default law refuses user-function and builtin calls, so tests must use lawful literal/constructor/arithmetic defaults, not invent callback defaults (`check/infer/walk/direct.rs:16,47`, `walk/methods.rs:173`). |
| Native inlining, guarded constant-return summary, scalar specialization | Preserve admission and release of each semantically invoked guest call even when the machine call/body is eliminated. A summary can replace computation, not erase an observable budget refusal. |
| Yield, park, wake, native/VM transfer, or continuation resume | Transfer the same owner and permits. Neither spend a new call nor release a still-live call. Scheduler fuel remains renewable and separate. |
| Spawn | The child inherits the immutable limit, not the parent's occupied depth. Reserve the thunk's root permit in its own fresh state as part of atomic task registration, before publishing a runnable task. Its synchronous calls extend that depth. Parent/spawn ancestry is diagnostic metadata only. A child waiting to start owns its root permit; pre-start cancellation retires it once. |
| Join, scope, task completion | Join/scope do not add guest depth themselves. A parked parent's permits remain occupied in that parent. Child retirement releases the child's permits; task-slot reuse starts a fresh state. |
| REPL entry | One root permit covers the active `resume_main` entry. Retained locals alone hold no permit between entries. Failed execution cannot resume a partially failed call; existing REPL rollback and saved-main ownership rules still apply. |
| Compiler-invoked `close` entry | Always admissible and carries an exempt permit. It neither increments nor decrements guest depth. An explicit guest call to `close`, and ordinary helper calls inside any close body, use ordinary guest admission. |

**Task count is not call depth.** Neither total tasks created nor simultaneously live tasks
is charged to this counter. This slice adds no aggregate task quota. A parent with a full
synchronous call allowance can still start a child with its own root allowance; nested spawn
ancestry must not reduce that child's allowance. This intentionally removes today's
accidental dependence on inherited diagnostic-stack length and is an intentional change from
the old policy. A workload creating many shallow tasks remains subject to separate
host/scheduler resource constraints; G-027 must not advertise itself as bounding total live
frames, heap, execution steps, or task creation. Simulation and production use the same
task-owned state; a seed affects scheduling, not configuration or per-task accounting.
Different schedules can choose different *first* failures where the existing concurrency law
permits that; this contract does not promise identical task-failure order across distinct
schedules.

Zero allowance can still run exempt close for arguments already transferred into a
refused host entry. If that cleanup attempts spawn, the prepared child's root is refused
at attempted depth one before scope/runnable publication. The cause names that prepared
child's logical identity, spawn site and thunk. Its pending capture/entry-argument owner
uses ordinary refused-call cleanup without acquiring or releasing a counted permit;
the signal returns to the spawning cleanup under existing primary/suppression rules.
The unadmitted thunk performs no body effects. This is the same admission and ownership
rule, not an aggregate task quota.

Cleanup does **not** receive a fresh allowance, a raised allowance, or a hidden
emergency-depth number. Existing admitted guest frames retain their permits until
retirement. Therefore a compiler-invoked close can enter at saturation, while its next
ordinary helper call may itself encounter the same limit. That failure is attached through
the existing primary/suppressed cleanup protocol, and remaining cleanup continues. This
preserves guaranteed cleanup entry from `CallAdmission::Cleanup`, **not every old near-limit
helper outcome**: today an exempt close still adds a diagnostic entry which later helper
checks count. The declared counter excludes that implicit entry, so one ordinary helper can
fit when one guest slot remains. This intentional accounting change is covered by its own
pending acceptance case. It guarantees cleanup entry and ownership processing, not
successful arbitrary guest work inside a close. Compiler-driven structural cleanup itself is
exempt; this depth budget alone supplies no termination/time guarantee for cleanup.
Cancellation shielding and ordinary scheduler fuel remain unchanged.


## Structured failure and host surface

Add a discriminated resource-limit cause to the **existing abnormal signal and unwind
carrier**, not another exception/unwind path. The payload is:

```text
ResourceLimit {
    budget: "guest-call-depth",
    limit: u32,
    attempted: u64,
    task: logical task identity,
    site: source site or explicit unavailable host-entry site,
    callee: logical callable identity
}
```

The shared carrier retains stack/spawn provenance and typed suppressed causes. The exact
host discriminant is `resource-limit`; the human first line is `resource limit reached:
guest-call-depth (limit L, attempted A)`. The existing panic, cancellation, and termination
causes remain distinct. The carrier's historical Rust name need not force an unrelated
module rename, but the API must expose the cause rather than asking clients to parse
`Panic.message` or a rendered string. Existing `RunOutcome.failure` / `TestRun.failure` text
may remain compatibility projections; add the typed failure to the host result and JSON
adapters, generated from the same carrier. Successful output and existing non-budget
failures retain their current rendering. A budget outcome has process code 1 unless it is
suppressed beneath an already-primary explicit termination, whose existing status precedence
remains authoritative. `driver.finish()` still runs once.

Classify exhaustion as FD-08: the affected guest execution stops through the ordinary
structured propagation. It is not a `Result.Err`, not a catchable third guest failure
channel, not numeric panic, not cancellation, and not a machine-stack trap. In a child it
cancels siblings and propagates after the scope is quiescent, retaining the first failure
and cleanup suppression order. No `supervise` implementation is part of this slice. A host
may explicitly start a fresh execution with a different declared limit; neither guest code
nor a replay adapter silently retries the failed computation. Source/compiled artifacts may
be reused, but failed runtime frames, partial task states, and consumed resources may not.

Argument, place-index and default evaluation keep their existing order. At a scheduler
checkpoint reached before call ownership transfer, an already-pending cancellation or scope
failure is delivered first. Once the call reaches ownership transfer, admission is atomic
with that entry: decide admission and account for its entry fuel before a new body
instruction or scheduler yield. A refused call starts its unwind with the resource-limit
primary; an admitted call whose entry exhausts scheduling fuel yields at the body
continuation, retaining its permit. Native must implement this same boundary, including
summarized calls; this is part of the amended transition contract, not an assertion that
today's native/VM fuel placement is already identical in every case. Cleanup checkpoints and
the existing first-primary/suppression law govern later signals.

A call that has taken inout or by-value resources before refusal owns them and closes them
in reverse structural order; it performs no body side effects and no inout copy-out. The
refusal path must retain an explicit pending argument owner even if it avoids allocating all
unused callee local registers. Depth arithmetic itself is checked before increment, so
maximum configured values do not wrap. FD-07 allocator failure remains a separate limit on
what cleanup the host can execute.

The limit is immutable within one execution and recorded with simulation/replay input
identity. Reject an attempted replay with a different limit explicitly. Constants still
cache deterministic value/panic results under `[R-CONST]`; a contextual resource-limit
outcome is not cached as a constant panic or successful result. Current checked
constant/default bodies cannot make guest calls, but the distinction belongs in the typed
outcome match rather than being lost by a generic panic-string cache.

Use one public host configuration field, `max_call_depth: u32`, and explicit limit-bearing
run/test/native entrypoints; existing convenience entrypoints select the documented default.
The CLI spelling is `--max-call-depth N` for guest execution commands (run, test,
simulation/replay and REPL), parsed as a nonnegative decimal `u32`. Invalid or unsupported
configuration is a host configuration refusal before guest execution, distinct from an
in-run `resource-limit`. Compilation/check/format commands do not consume this option. Do
not infer a different default from selected backend or host stack. The detached runtime's
existing `usize` frame setter need not be narrowed; only the common portable range and
structured observation are required.

Detached `wizrt` images retain ADR-0115's format, validation, steps, registers, and output
defaults. Their existing frame limit already counts entry and calls for the restricted
supported image surface. Extend its typed depth-failure payload/host rendering to the same
identifier, configured maximum, and attempted count, with body/PC attribution when source is
absent. This is a host-outcome change, not an artifact-format expansion or permission to
accept default-argument bodies. Do not fold the freestanding crate into `wizc` or import the
compiler into it; its independent representation implements the same small admission law.


## Native implementation boundary

There is no current uniform native guest-depth owner. VM native entry checks trace length
before push (`vm/exec.rs:3334`); suspended native calls check the *saved* call-frame vector
and return fallback (`native.rs:2489`); generated direct calls guard a fixed
machine-register window (`native.rs:8759` onward). These are different quantities. The
direct guarded-return summaries (`native.rs:8682`) also need logical admission even though
they return without a native callee frame.

Extend the existing native continuation machinery into a **guest-call trampoline shared by
VM-hosted and standalone native execution**. At a semantic call, generated code yields an
explicit call request with caller continuation, argument ownership, target and site. The
trampoline obtains the permit, enters a native child or the appropriate VM body, and returns
through that continuation. Reuse `NativeCallFrame`, register pooling, and continuation PCs;
do not introduce a second interpreter for scalar bytecode. Ordinary native arithmetic/loops
remain compiled. A native-only eligible call graph can be driven by `run_scalar` using the
same trampoline without a VM requirement. Native graphs that require unsupported semantic VM
operations keep explicit preparation/eligibility refusal; reaching an internal machine-depth
guard on an otherwise supported scalar graph is not such a semantic refusal.

This is the correctness baseline, not a proposal to disable the native backend or raise its
physical stack. Any retained direct-call optimization must prove the same
permit/continuation behavior, including summarized returns, before becoming eligible. The
current `NATIVE_MACHINE_DEPTH = 256` is a representation guard, never the user limit. After
all guest calls use heap continuations it may become unnecessary for those paths; only
delete that guard/buffer when no producer still depends on it. No larger host stacks or
physical-depth knob is part of the contract.

Transfers at yield/fallback must preserve the exact current program point, live values,
cleanup owner and permit. `abandon_calls_for_vm_fallback` currently restores the root call
PC and discards saved native call frames (`native.rs:2437`); blindly decrementing/charging
at that rewind would invent new logical calls. The admission-aware implementation must
transfer continuations directly, or explicitly prove and account for an unobserved
speculative retry without duplicating semantic entry. The implementation must use direct
continuation transfer. Standalone `run_scalar` currently returns a string error on
`VmFallback` (`native.rs:4712`); that remains an unfinished source requirement until the
trampoline can continue supported calls. Passing a finite native/VM result comparison is not
evidence that this boundary is complete.


## Rejected

Raising the fixed 4,000 constant was rejected: it preserves the divergent accounting at
the interpreter, task and native boundaries and offers no structured outcome. A
host-stack-size guard was rejected: it is target-dependent and cannot give one guest
budget. A second failure mechanism was rejected in favour of the existing detached-limit
precedent and the runtime unwind. The deletion-alternative row of the subtraction table
below carries the same three.

## Interactions

- Memory: none; heap guest frames already exist, and the budget counts admissions, not
  bytes.
- Effects: none.
- Authority: none; the limit is host configuration outside `RuntimeDriver` and grants.
- Concurrency: FD-08 and FD-03 are extended with typed child resource-limit propagation;
  FD-04, FD-05, FD-07 and FD-09 are preserved.
- Tooling: one typed cause and one configuration field through the host APIs, the CLI and
  replay; no catch construct and no source rewrite.
- Native and component boundaries: the native trampoline and generated helper interfaces
  change and need ownership review; no new foreign library, native-stack wrapper or signal
  handler.
- Self-hosting: none.

## Migration status

This is an observable semantics and host-report change, not a module extraction. Under
[ADR-0126](0126-stability-is-earned-in-stages.md), the current pre-baseline implementation
lands directly against this accepted law. If a baseline is declared first, changed default,
failure classification, task/cleanup accounting and host schema follow its language-level
and toolchain migration contract. No new guest catch construct, source migration spelling,
or migration epoch is introduced by this pre-baseline decision.

An optional first mechanical extraction may centralize the current 4,000 threshold,
message and boundary predicates without changing observable behavior. Its typed inputs
must retain the distinction between pre-push traces, post-push traces, task registration
and saved native frames. Keep argument transfer, fuel, entry drops, fallback and unwind
ordering unchanged and compare finite ordinary observations. It is not the new logical
counter or a completed G-027. Remove that legacy policy when the new owner replaces it.

Implementation then proceeds in dependency order:

1. One immutable limit and task-owned admission owner plus typed cause; tree/VM roots,
   calls, refused argument owners, task save/install/registration, REPL and host results.
   The owner belongs below backend representations, outside `RuntimeDriver` and grants.
2. Native guest-call trampoline, summaries, native/VM transfers and standalone scalar
   entry through the same semantic permits. Preserve actual native execution.
3. Detached host payload, execution-profile APIs/CLI/replay, independent Core acceptance
   and portable target gates. Artifact bytes and other budgets remain unchanged.

## Acceptance

The [retained acceptance plan](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-budget-2026-09-05.md#acceptance-plan)
names all fourteen controls, exact limits and observations. They are pending, not test
results: root entry 0/1; four-frame named calls; closures/function values; loops/sequential
calls; synthetic lawful defaults/constants; transferred resource/inout refusal; saturated
implicit close; implicit close with one helper slot; independent task roots/ancestry;
child failure with shielded cleanup; native handoff/summaries; REPL/fresh execution;
primary-cause precedence; and profile/abstract-minimum accounting.

Use classified canonical guest fixtures, host limit injection and a separately derived
transition oracle that does not import the production admission owner. Native-on/off
observations include output, typed cause, cleanup order, task trace and permits through
ordinary forced yield/continuation transfer. Existing ownership, cancellation, native
fallback and REPL regressions remain required; after integration only obsolete panic
classification assertions change, with original workloads and historical evidence retained.

The 65,536 abstract-owner test establishes arithmetic and configuration support, not deep
guest execution or memory sufficiency. Actual portable-depth execution requires its own
reviewed lawful acceptance before that stronger claim. This record contains no guest runs,
new independent oracle results, timing, performance parity, aggregate memory ceiling,
all-platform execution, or general native translation proof.

## Subtraction and cost

| Required rubric row | Assessment |
| --- | --- |
| Thesis contribution | Makes heap guest frames and portable embedding an explicit host contract rather than a fixed legacy stack cutoff. |
| Real-program demand | Existing FizzBuzz, inout and structured concurrency examples exercise the relevant distinctions; native/resource/cancellation regressions supply exact transition obligations. A larger-call workload is not fabricated as existing demand. |
| Soundness surface | FD-08, call ownership and backend conformance; finite independent tests are conformance evidence, not a semantic proof. |
| Compiler complexity | No new syntax, inference rule or formatter. Runtime admission metadata and native continuations are the substantive work. |
| Runtime trusted base | Native generated/helper interfaces change and require explicit lifetime/ownership review; no new foreign library, native-stack wrapper or signal handler. |
| Interaction count | FD-08 and FD-03 need explicit extension; FD-04/05/07/09 and capability boundaries must be preserved. |
| Tooling burden | One typed cause/configuration through host APIs, CLI and replay; clients need no source rewrite or catch construct. |
| Migration | Default/outcome/task-accounting changes are observable and follow this accepted law and the actual stability stage. |
| Deletion alternative | Reject merely raising 4,000: it preserves divergent accounting and no structured outcome. Reject a host-stack-size guard: it is target-dependent and cannot give one guest budget. Reuse the existing detached limit precedent and runtime unwind instead of inventing another failure mechanism. |

## Rationale

One logical admission rule makes the host profile portable while leaving renewable fuel,
task creation and allocator failure distinct. Reusing one abnormal carrier preserves
resource ownership and suppression; extending native continuations preserves compiled
execution without tying guest behavior to physical stack depth. The existing detached
65,536 default supplies a common profile, not an empirical memory guarantee.

## Revisit if

Revisit only with a concrete accepted program or portable-host constraint showing that
this declared profile or ownership rule cannot be supported, with retained observations
and a superseding owner decision. A representation limit or an unmeasured performance
guess does not silently change the guest contract.

**Amended 2026-11-09.** "No `supervise` implementation is part of this slice" described that slice and is not a limit on the construct. Under [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md), a child's resource limit reaches its owner under FD-03, where a supervisor may apply policy, and the FD-08 text that forbids catching, resuming a failed frame and automatic replay is unchanged: a supervisor does none of the three. At the root, the host may still choose another declared budget for a fresh run.

**Amended 2026-11-21.** A component call's fuel is a second budget beside the call depth: its exhaustion is a `ResourceLimit` whose `budget` is `component-fuel`, a constant of the toolchain rather than a declared option ([ADR-0223](0223-eight-corrections-close-the-security-audit.md)).

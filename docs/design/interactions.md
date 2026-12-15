# Interactions and failure domains

This document states what each kind of failure ends and how each pair of features behaves
where they meet: the cross-feature contract required by
[ADR-0130](../decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)
and roadmap item G-122. A feature that changes a row changes this document and its
executable gate in the same slice. `current` describes the shipped tree; `planned` names
accepted law whose implementation milestone has not held.

## Unified failure-domain table

No subsystem defines an additional meaning of failure locally. Expected failures remain
data, bugs end a fault domain, and cleanup uses the one structural unwind.

| ID | Failure | Domain ended or refused | Cleanup | Reported payload | Replay | Catch, convert, or restart |
| --- | --- | --- | --- | --- | --- | --- |
| FD-01 | `Result::Err` | No domain ends; the current operation returns | Normal control flow closes values as ownership leaves scope | The declared error value | Only when caller code explicitly invokes the operation again | `match`, `try`, or an explicit conversion may handle it |
| FD-02 | Panic | The innermost enclosing `supervise` domain or actor turn, otherwise the process after structured propagation | Shielded structural unwind; later cleanup failures are suppressed on the primary panic | Panic, stack and spawn chain, cancellation, and suppressed cleanup failures | Never automatic | Ordinary code cannot catch it; a supervisor receives a `Fault` and may propagate, convert, restart cleanly, or stop |
| FD-03 | Child panic, or accepted G-027 resource-limit failure | The child ends; its scope cancels siblings and propagates the first typed cause to its owner after quiescence | Every retiring task performs shielded structural unwind before the scope reports | The primary typed cause plus spawn chain and suppressed cancellation or cleanup failures | Never automatic | A supervisor outside the failed scope receives the typed cause as a `Fault` and chooses policy; otherwise it reaches the owner as a raise |
| FD-04 | Cancellation | The targeted task and its structural descendants retire; the owning scope remains until quiescent | Level-triggered cancellation cannot be discarded; cleanup is shielded | Cancellation ancestry and any suppressed cleanup failures | Never automatic | User code may observe it only to clean up; it cannot convert or discard it |
| FD-05 | Process termination | The process ends after every task and cleanup plan retires | The same structural unwind runs; later exit requests and cleanup failures are suppressed | Requested status plus the retained primary and suppression chain | Never | Guest code cannot catch or restart process termination |
| FD-06 | All-blocked deadlock | The process fails because no task can make progress | Structural unwind runs for all owned values | A deterministic deadlock panic and, when available, the wait graph | Never automatic | Not catchable; simulation or tooling may diagnose it before rerun |
| FD-07 | Out of memory | The allocation or process fails at the enforcing host boundary | Already-owned values unwind only when the host can still execute cleanup; no stronger promise is made | A host allocation failure or process failure, attributed to the allocation boundary | Never automatic | No guest catch or restart guarantee; isolation belongs to the host or component boundary |
| FD-08 | Execution-budget exhaustion | A bounded query or artifact stops. A guest depth, memory or component fuel refusal stops the task and propagates structurally | Transferred arguments and live guest owners unwind under shielding. Implicit close can enter at saturation. Ordinary helpers remain budgeted | The [resource limit](../spec/07-errors.md#execution-budget-failures) names the budget, limit, attempted count, task, callee and site and retains typed suppressed causes | Only an explicit fresh execution. Replay requires the recorded depth and memory limits | In a child the typed cause reaches the owner under FD-03, where a supervisor may apply policy. At the root the host may choose another declared budget |
| FD-09 | Cleanup failure | The cleanup operation fails, not the already-ending domain | Remaining cleanup still runs in reverse structural order | First cleanup failure when cleanup is primary; otherwise a suppressed failure on the existing primary | Never automatic | Cleanup cannot catch itself; the enclosing result or typed abnormal report owns it |
| FD-10 | Host I/O error | No fault domain ends unless caller code turns the error into a panic | Normal ownership rules | A typed `Result` error from the runtime driver | Only by explicit caller action | Ordinary `Result` handling and conversion |
| FD-11 | Capability denial | The operation or launch is refused before excess authority is exercised | No special cleanup before launch; normal unwind for a refused in-run operation | A structured denial naming required and granted authority | Only after an explicit grant or policy change | Report or convert as an expected request failure; never reinterpret as panic |
| FD-12 | Component trap | The component instance ends; the host process and supervisor remain | Component-owned resources close at the component boundary | `FailureCause::ComponentTrap` with the component, instance, trap code and message, host kind `component-trap`, on the one unwind carrier ([ADR-0196](../decisions/0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)) | Only from a clean component entry point under explicit supervisor policy | The outer supervisor receives a `Fault` of kind `ComponentTrap` and may propagate, convert, restart, or stop; it cannot resume the trapped instance. Delivered and `tested` by `crates/wizc/tests/component.rs`: the store is dropped, the next instance works, and a panic or resource limit inside an import traps the instance but raises the original failure |
| FD-13 | Native crash | The process ends because trusted native code has no smaller enforced domain | Host process cleanup is best effort; no guest unwind guarantee survives memory corruption | Host crash information with native-boundary attribution when available | Never automatic | Not catchable or supervisable inside Wizzy; a wrapper's contract violation, a callback panic and a C error code are not crashes and are contained or returned as ordinary failures |
| FD-14 | Malformed package | Resolution or build is refused before package code runs | Temporary resolver state is discarded | A deterministic validation error naming the invalid artifact and evidence check | Only after inputs change | The package tool reports it; no package hook handles its own rejection |
| FD-15 | Build-plugin failure | The isolated plugin invocation ends; the build fails closed | Sandbox outputs not declared complete are discarded; owned sandbox resources retire | Structured plugin failure, declared outputs, and provenance | Only by an explicit new build attempt | The build driver reports or retries; the plugin cannot widen its sandbox |
| FD-16 | Scheduler failure | The runtime process ends; scheduler integrity is process authority | Best effort only; guest cleanup is not promised after scheduler corruption | Runtime failure with scheduler attribution when available | Never automatic | Not catchable or restartable inside the failed runtime |
| FD-17 | Actor failure (designed, ADR-0232) | The actor, for good: its turn ends and every caller, waiting or later, raises the fault at its call | The turn's shielded unwind cleans its arguments and the actor's fields | The turn's fault, its kind and chain, with each caller's call site added | Never automatic: restart is constructing a new actor | A caller inside `supervise` receives `Err(fault)`; otherwise the fault propagates from the call |

Rows FD-01 through FD-06, FD-09, and FD-10 describe implemented behavior at the current
scope. The [G-027 runtime](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md) adds
typed child resource-limit propagation and the per-task depth limit to FD-08.
[Guest memory](../spec/07-errors.md#guest-memory-budget) has one account for all
tasks. Compiler requests and detached artifacts keep their own budgets.
[STATUS.md](../../STATUS.md) states what holds today.
FD-04/05 shielding and first-primary precedence remain: termination zero with a non-cancellation
cleanup failure becomes status 1, including a suppressed resource limit; a primary nonzero
termination keeps its status. FD-07 allocation failure still limits what host cleanup can
execute, and FD-09 promises remaining cleanup processing, not arbitrary helper success.
FD-11 is implemented at whole-program launch and at attenuation: a capability that lacks a
right answers `Err(Denied(Denial))` naming the required and granted rights and the enforcer.
The minimal supervised fault boundary (`supervise`) is implemented for panics and
resource limits (FD-02, FD-03, FD-08); components, packages and build plugins are planned
at M2, and actors and their domains at M6. Native
crashes and scheduler failures deliberately remain process failures.

## Cross-feature interaction matrix

| ID | Mandatory intersection | Classification | Rule | Current evidence or owner |
| --- | --- | --- | --- | --- |
| IX-01 | Resources x cancellation x capabilities | Defined behavior | A capability or resource has exactly one cleanup owner; cancellation is level-triggered and cleanup is shielded, so authority cannot survive through a skipped close | Current resource and cancellation unwind, `implemented` where the M1 forms meet cancellation; the root `Caps` cannot cross between tasks (`capabilities_cannot_cross_a_data_channel` in `crates/wizc/tests/capability_threats.rs`); capability attenuation is owned by M2 |
| IX-02 | Transfer x channel buffering x panic | Prevention | A handoff commits to exactly one owner and discharges the resource obligation exactly once: an uncommitted value remains with the sender, a committed buffered value belongs to the channel until received or closed, and the owner that retires closes what it still holds, under cancellation, close, panic and abandonment alike | [ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md); current rendezvous and buffered channels, spawn arguments and task results are `implemented` on the VM and the native tier against the four-state ownership model |
| IX-03 | COW slices x task sends x graph handles | Defined behavior | Ordinary data separates by value, unique storage may move, and graph handles remain values that resolve only in a domain of equal tag that holds their slot and generation; no operation exposes backing identity as semantics | Current COW rules; a send of unique storage moves it and an aliased send copies it with equal observable values, `implemented`; graph handles follow [ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md) and [ADR-0206](../decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) at M6 |
| IX-04 | Effect rows x interfaces x stored closures | Prevention | An interface requirement and stored callable carry an authority ceiling; every implementation and captured closure must fit it, inferred exercise remains separately reportable, and the authority a callable retains by capture is recorded apart from the authority its invocation may exercise, so storing, aliasing or returning a callable never turns unknown into authority-free | [ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md); current stored and returned function types carry rows, `implemented`; a `try` conversion is held to the `ConvertsTo` ceiling |
| IX-05 | Native callbacks x suspension x supervision | Trust boundary | Generated native contracts declare callback duration, affinity, and re-entry; native calls are dirty and not cancellation points, and a native crash remains outside supervision; a component's import is a Wizzy callable entered through the same dirty entry, and the component call is neither a checkpoint nor a park (`crates/wizc/tests/component.rs`); a native callback fault is the outer call's pending fault, raised at its site on return (`crates/wizc/tests/native_binding.rs`) | [ADR-0128](../decisions/0128-there-are-two-foreign-boundaries.md), delivered at M2 |
| IX-06 | Package build plugins x authority x provenance | Prevention | Plugins run only with declared, locked inputs and capabilities; undeclared reads, writes, tools, environment, time, or network are denied and outputs bind to provenance | [ADR-0129](../decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), delivered at M2 |
| IX-07 | Actor state x panic x shared memory | Defined behavior | A failed actor discards private state and reports outward; ordinary actors serialize state, while expert shared cells define atomic update or poison without exposing partial mutation | [ADR-0130](../decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) and [ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) at M6 |
| IX-08 | Behavior facets x native calls x timeouts | Explicit trust boundary | A call's summary carries the nondeterministic, termination, and unknown facts it reaches; native calls require a declared deterministic simulation or are refused, a component call needs none because its imports are the Wizzy callables the simulation replaces, and no hidden timeout is invented | A call through a stored function value carries every behavior facet (`crates/wizc/src/check/effects/walker.rs`); component evidence is `component-enforced` on every wrapper of an export, a binding's wrapper is `trusted-native` or `opaque-native`, and under simulation a native call is answered by its declared twin or refused as `native-twin-none` (`crates/wizc/tests/native_binding.rs`) |

Every row is either prevention, defined behavior, or an explicit trust boundary. An
accepted feature that makes a row incomplete cannot ship until the row and its executable
acceptance evidence are updated.

The specified M1 delivery boundary is recorded by
[ADR-0155](../decisions/0155-milestone-evidence-follows-delivery-stages.md).
IX-02 first qualifies current tasks, channels and resources; later capability delegation,
foreign resources, supervision and actor mailboxes extend the same ownership model.
IX-04 first qualifies current callable storage and interface calls; package and foreign
callback consumers add their boundary evidence when they ship. Neither current-path
qualification establishes those later claims.

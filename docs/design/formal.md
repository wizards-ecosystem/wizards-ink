# Wizzy Core and evidence

Wizzy Core is the small calculus every surface construct is translated into, and it is
the definitive answer to what a construct means.

This page lists the theorems stated over that calculus and the evidence class each one
has today; every claim of a guarantee anywhere in the documentation names one of those
classes in the sentence that makes it.

Decision: [ADR-0023](../decisions/0023-theory-first.md), identity superseded by
[ADR-0125](../decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md),
sequencing amended by [ADR-0042](../decisions/0042-theory-sequencing.md), and its
executable-relation gate clarified by
[ADR-0085](../decisions/0085-the-core-gate-is-an-executable-relation.md).

The written calculus is a release gate and gates M2. No theorem gates a release;
mechanization is a parallel track ordered by what each theorem protects. Every guarantee
names its evidence class in the sentence that claims it. The vocabulary below is closed.

**Historical status, 2026-09-04: the executable-relation gate for that implementation is held.**
[formal/core.md](../formal/core.md) closes the machine relation, static judgments, total
surface elaboration, and primitive boundary for the shipped language. T1 to T7 are `specified`; none is `argued` or
`mechanized`.

**Current status.** The Proofs row of [STATUS.md](../../STATUS.md) states which propositions
are `argued` in [formal/arguments.md](../formal/arguments.md) and which stay `specified`, and the
[theorem table](#theorems) below agrees with it; none is `mechanized`.

The older rule, “each theorem lands before or with the feature it guarantees,” is gone.
A theorem is a statement about an artifact, and that rule had asked for proofs before the
Core artifact existed. The executable relation now provides the stable subject that the
proof track needs.

**Extension.**
[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) specifies
declared guest-call depth and resource-limit transitions in Core. The
[runtime record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md) is its implementation
evidence and [STATUS.md](../../STATUS.md) states what holds today. The historical relation
gate and existing arithmetic/inout conformance do not establish those transitions. No Foundation milestone or new proof is
declared here.

## Evidence classes

These six classes describe Wizzy's own evidence. `cited` marks a result established by an
external source rather than a claim that Wizzy reproduced it.

| Class | Meaning |
| --- | --- |
| `implemented` | The named behavior exists in the source at the cited revision; no broader correctness claim follows |
| `tested` | Executable retained evidence checks the named behavior in its stated scope |
| `specified` | A closed rule or proposition states the behavior precisely; it has not thereby been proved |
| `argued` | A retained review or proof argument covers the stated premises without a machine-checked artifact; for a Core proposition it is a page in `docs/formal/` beside the relation ([ADR-0204](../decisions/0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md)) |
| `mechanized` | A checked proof artifact establishes the stated proposition under its recorded assumptions |
| `assumed` | The claim is a design premise or dependency not established by retained project evidence |
| `cited` | An external source reports the result; Wizzy imports the fact without claiming to have reproduced it |

## Why a formal core

Wizzy's compiler holds a rich model of what programs do. An evidence-bound language backs
that model with a small Core calculus and, over time, proofs for the guarantees the docs
promise. The current relation gives one definitive answer for each shipped construct and
keeps proof claims distinct from conformance tests.

The 2025 and 2026 reference bar includes OCaml's DRF-à-la-Mode (POPL 2025) and the Verona
line's region work (Reggio, OOPSLA 2023; dynamic region ownership for Python, PLDI 2025).
Those projects publish proved race-freedom results, `cited` here and not reproduced.
Wizzy's T5 is only `specified`: it states race freedom for the shipped Core without
`Shared`, but nobody has proved it for Wizzy. DRF-à-la-Mode proves its result for
OCaml's mode-annotated fragment over an Iris model whose premises are modes, capsules and
reader-writer locks; it is a proof template for T5's re-argument under task migration
([G-093](../../ROADMAP.md#after-the-preview-m6),
[ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)),
and Wizzy's premise is different, green-task confinement established by the scheduler's
handoff with no user-visible modes, so the template's proof is not borrowed with its
names.

## Wizzy Core

**[formal/core.md](../formal/core.md).** The pre-extension relation gate is held. It covers
the following behavior; the ADR-0137 budget amendment and the M1 surface forms
([ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)) have their
own rules, and every rule names the corpus program that exercises it:

- values, `let`/`var`, blocks, nominal data with labeled variants and struct updates,
  generics, patterns with `if let` and `while let`, ordering chains, fixed-width integers,
  raw floats, and derived operations;
- by-value, call-scoped `read`, and two-phase `inout` parameters, second-class places,
  caller-owned read temporaries and defaults, exclusivity, and COW
  values;
- nominal authority plus complete capture summaries, including provenance, forwarding,
  cleanup type positions, behavior facets, uncertainty, and the rows function types carry;
- interfaces, conformances, and `try` conversion through `ConvertsTo`;
- resources, structural ownership, partial moves, normal cleanup, and re-entrant unwind;
- `spawn`, scopes, tasks, channels, derived `Transfer` and moves
  between tasks, fuel scheduling, cancellation, child failure, and supervised domains;
- capability values, their attenuation and revocation, and their crossing into tasks only
  inside `Delegated<C>`; the network, child processes and secrets; the launch modes;
- native bindings and components, their evidence sets, and the dirty entry;
- one runtime-driver relation for host effects, simulation, replay, process termination,
  and `main` results.

Surface-to-Core elaboration is total for every shipped lowered construct. An exhaustive
Rust match in `crates/wizc/tests/corpus.rs` maps every variant of every AST enum the parser
produces to the Core rules that give it meaning, so a new variant does not compile until it
names them, and the corpus test fails while a rule the match names is written in no passing
corpus program. The same file lists every Core rule id, and fails while one is claimed, in a
program's `// rules:` header, by no passing program: a static `S-` rule by any program, every
other rule only by a `run` program, whose `test` blocks run on the VM and whose `main` runs on
the VM and the native tier. Two rules only a Rust test reaches are named in that list. That a
claiming program shows its rule's behaviour, and that the list is the rule set of
[core.md](../formal/core.md), are reviewed at a release, not tested
([ADR-0204](../decisions/0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md)).

Actors have specified rules in this Core version, but are not implemented or covered by
the paper arguments. `Shared`, information-flow labels, refinements, tagged strings,
user trait implementations, and graph-domain handles remain outside this Core version,
as do package resolution and the install diff; manifest soundness is stated over a
function's ceiling. Each absent construct must extend the relation before it ships.

## Theorems

The rows are ordered by what they protect, not by release. `specified` means the
proposition and everything it quantifies over are closed; it is not a proof claim.
Every `argued` row below covers the actor-free fragment. Actor clauses remain `specified`.

| Theorem | Statement | Status | Leans on |
| --- | --- | --- | --- |
| Type soundness | well-typed Core programs step, finish, or produce a defined signal | `argued` as [T1](../formal/core.md#8-stated-propositions) in [arguments.md](../formal/arguments.md#t1-type-soundness), under an honest driver and foreign code that returns | standard progress/preservation; marked recovery |
| Authority/capture soundness | the full summary conservatively covers exercised nominal authority | `argued` as [T2](../formal/core.md#8-stated-propositions) in [arguments.md](../formal/arguments.md#law-1-authority-and-manifest-soundness) | Capless, Effekt capability passing |
| Capability safety | capabilities are unforgeable, attenuate only downward, stop at revocation, and reach a task's authority steps only through `Delegated` | `argued` as [T8](../formal/core.md#8-stated-propositions) in [arguments.md](../formal/arguments.md#law-1-authority-and-manifest-soundness) | object-capability discipline |
| Value semantics and exclusivity | COW/reuse preserves observations and inout holes cannot be read | `argued` as [T3/T4](../formal/arguments.md#law-2-value-semantics-and-exclusivity); that the VM and native memory engines are instances of the argued sharing machine is `assumed` | mutable value semantics, FBIP/Perceus |
| Transfer and cleanup | every linear value has one owner at every step and is cleaned exactly once, except one held by a task blocked inside a cleanup at a deadlock | `argued` as [T10/T11](../formal/arguments.md#law-3-transfer-and-cleanup) | linear types, structured concurrency |
| Data-race freedom | shipped Core without `Shared` gives no two tasks the same mutable guest place | `specified` as [T5](../formal/core.md#8-stated-propositions) | DRF-à-la-Mode as a proof template |
| Production preemption | FIFO selects a continuously runnable task within one slice per predecessor | `specified` as [T6](../formal/core.md#8-stated-propositions) | fuel-counted scheduling |
| Scope and termination quiescence | results emerge only after structural children and cleanup plans retire, except a task stranded inside a cleanup at a deadlock | `argued` as [T7](../formal/core.md#8-stated-propositions) in [arguments.md](../formal/arguments.md#law-4-supervision-and-quiescence) | structured concurrency and shielded cleanup |
| Fault containment | a supervised domain dies whole and is reported only once quiescent, nothing else converts a failure into a value, and restarts neither overlap nor replay | `argued` as [T12](../formal/core.md#8-stated-propositions) in [arguments.md](../formal/arguments.md#law-4-supervision-and-quiescence) | Erlang/OTP supervision, Trio nurseries |
| Simulation adequacy | production and simulation are one relation; a run is determined by its replies, and every argued law holds in both modes | `argued` as [T13](../formal/core.md#8-stated-propositions) in [arguments.md](../formal/arguments.md#law-6-simulation-adequacy) | deterministic simulation testing |
| Manifest soundness | a public function's ceiling and evidence conservatively describe what a call of it can exercise | `argued` as [T9](../formal/core.md#8-stated-propositions) in [arguments.md](../formal/arguments.md#law-1-authority-and-manifest-soundness), under the premise that a restricted launch refuses every native reach no `native:` grant names, which the launch implements ([ADR-0212](../decisions/0212-a-restricted-launch-names-every-native-binding-it-runs.md)) | capslock's caveats as the negative baseline |
| Actor isolation and acyclic handles | only one turn of each actor is live; actor handles form no cycle and no live turn owns its own handle | `specified` as [T14](../formal/core.md#8-stated-propositions) | [ADR-0232](../decisions/0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md) |

Memory-engine correctness (Perceus garbage freedom, drop-guided reuse, and TRMC) is
imported rather than reproved. The published algorithms' results and the claim that a
future implementation faithfully instantiates them are `assumed`; green-task
confinement will be an explicit premise of the later proof.

## Mechanization

Lean 4 is the proof environment; the development is built by its own command and never gates a landing (ADR-0234).
Iris/Coq remains the fallback if concurrent separation logic is needed for T5. This
choice does not upgrade any current result: none is `mechanized`, and the paper arguments in
[arguments.md](../formal/arguments.md) stay `argued`.

## No part of this requires an AI

The calculus is the definitive answer to “what does this construct mean?” The same
compiler queries serve refactoring tools, editors, and `wzi check`; no part of the
language, toolchain, or theory requires an AI.

# Wizzy vision

This page says why Wizzy exists: one thesis, why its parts belong together, what would prove
it wrong and where it expects to lose. The sections after the bet are the reference the design
is judged by: the identity register, goals, non-goals and the subtraction rubric.

## The thesis

**Value semantics with no ownership syntax, compiler-optimized reuse, effects that follow what
code captures, capabilities as values, structured concurrency and a queryable compiler, designed
as one system, give a language that is safe by construction, simple to read and fast enough for
long-lived software.**

None of the six is new, and the [research inspirations](#research-inspirations) name where each
comes from. The claim is about the combination: each mechanism removes a burden that another
would otherwise put in the source, so the whole asks less of the programmer than any part does
alone. That is what [ADR-0125](decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
means by frontier-first, human-first and evidence-bound: the compiler carries the difficult,
mechanically checkable reasoning, the programmer-facing model stays small, and no claim goes
past its evidence. The proving ground is durable backend and userland software: services,
command-line tools, compilers, build and package tools, and the userland of an operating system.

## Why the parts belong together

**Values keep the heap simple.** Assigning or passing a value gives the receiver its own copy,
so no change is ever visible through another name, and there are no references whose lifetimes
someone must annotate. With no aliasing the ordinary heap is acyclic, so reference counting
reclaims it without a cycle collector. Structures with identity, such as a graph with back
edges, live in an arena that hands out checked handles.

**Reuse makes values affordable.** A copy is shared until one side writes, and a value with one
owner is updated in place, so passing a large list costs a count, not a copy. This is the
Perceus and Lean 4 engine under Swift's value surface. Value semantics without it copies too
much; the engine without value semantics needs ownership annotations to be sound.

**Exact counts give cleanup a place.** A `resource`, such as a file or a socket, has one owner.
Its type declares one `close`, and whatever is still live when its binding's block ends is
closed there, newest first, on every exit: a return, a failing `try`, a panic or cancellation.
No exit path carries cleanup code, and a second use of a moved resource is a compile error.

**Scopes give tasks a place.** A task starts inside a `scope` and ends before the scope does.
It captures copies and moves its resources in, so it shares no mutable state with its parent,
and the scope is where its cancellation is delivered and its leftovers are closed. No `async`
colors a function, because the compiler infers where one can suspend.

**Effects follow captures, so authority is computed.** An effect is a kind of authority a
function may exercise: `io` for the console, `fs.read` for files, `net.connect` for the network.
A function's effects are what its body reaches directly, through its calls and through what it
captures, and a stored function's type carries them, so authority cannot hide in a closure. The
compiler checks each `uses` clause against the body, `wzi fix` writes the clauses, and the sum
is the program's authority: a launch that grants less is refused before `main` runs.

**Capabilities make authority a value.** A permitted launch hands `main` a root capability that
no program can construct, and the standard library narrows it into values that carry less, such
as a read-only view of one directory. Because values cannot be forged or shared by reference, a
narrowed capability reaches only what it carries, and a task receives one only through
`delegate`. The ambient forms of the standard operations remain beside the capability-taking
ones, so a program that takes no `Caps` is still ambient, though a dependency's public functions
are refused ambient authority. None of this is an operating-system sandbox.

**The queryable compiler shows what it inferred.** Simple source means the compiler knows more
than the text says: types, effects, authority, where a value is copied, what is cleaned up and
where a task can suspend. One query engine answers those questions for the command line, the
editor and any other tool, so a reader checks a fact instead of guessing it. Inference that
could not be inspected would make the source unpredictable.

Take one part away and another needs syntax. Without value semantics, effects, capabilities and
tasks need ownership annotations to be sound. Without reuse, value semantics is too slow to keep.
Without scopes, cleanup and cancellation lose their place. Without the query engine, everything
the compiler inferred is invisible. [STATUS.md](../STATUS.md) says how much of this runs today
and at which evidence class; the safety arguments are `argued` on paper, and none is
`mechanized`.

## The bet

Wizzy bets that value semantics with no ownership syntax is enough: a durable service can be
written without annotating lifetimes, run fast enough that its authors never need them, and be
read by someone who can predict where it copies.

The bet is wrong if any of these is shown:

- representative programs need ownership annotations to run acceptably;
- readers cannot predict where a program copies, moves, suspends or cleans up;
- a program exercises authority its launch did not grant, other than through a native binding,
  a child process or an ambient operation the design admits;
- tasks, values, moved resources and actors cannot express a representative service without
  shared mutable memory;
- a tool asks a question the one query engine cannot answer at the precision it needs.

Each is a kind of evidence the [identity register](#identity-register) accepts: a failing
representative program, a security finding, a proof conflict or a reproducible measurement.

We expect to lose: `wzi run` to anything compiled, because it is a VM; compiled Wizzy to Rust
and C++ on peak speed and memory, because reference counts and copy-on-write cost something; to
Go on compile speed and library breadth; and on graph-heavy code, where identity lives behind
arena handles rather than pointers. These losses are published beside the wins, as comparisons
on a named machine
([ADR-0176](decisions/0176-performance-numbers-are-information-not-doors.md)).

### Agents, as a consequence

Wizzy is complete without any AI: no model is needed to parse, check or run a program. The
compiler's answers exist for people, and they also leave a coding agent less to guess: what can
appear at a position, what authority code holds, what a failed check means. Generated and human
edits face the same contracts, and passing them proves neither edit correct.

The second bet follows: an agent writing Wizzy reaches a correct program that stays inside its
authority more often, and in fewer repair turns, than the same agent writing Python, TypeScript,
Go or Rust. We expect to lose where a task leans on library knowledge, because models have seen
far less Wizzy. G-137 measures three areas on named hosts and models: first-run check and test
results, repair turns to a green run, and authority violations. The bet is wrong if Wizzy leads
the best of those languages in none of them.

## Identity register

[ADR-0125](decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
records the constitution: sixteen identity-level commitments, each revisitable only with
evidence that the current choice materially fails Wizzy's target programs or central
guarantees. This register classifies every major choice exactly once. The classes are
`identity` (reopened only by the evidence its row names), `baseline contract` (frozen
for a declared language level under
[ADR-0126](decisions/0126-stability-is-earned-in-stages.md), changed only through a
migration), `current implementation` (what the tree does today, replaceable without a
record), `experiment` (running for evidence, not promised), and `deferred` (accepted or
refused for delivery, not a shipped guarantee). A crucible is a real program or corpus that
presses on the language's claims; the permanent ones, in
[G-110](../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface), judge every
feature. The evidence that reopens an identity
choice is one of: a failing representative program, a security finding, a proof conflict,
or a reproducible measurement. Nothing else does.

| Choice | Class | Record | Evidence needed to reopen |
| --- | --- | --- | --- |
| colorless suspension | identity | [ADR-0005](decisions/0005-colorless-concurrency.md), [ADR-0078](decisions/0078-contracts-use-clauses-not-closed-syntax.md), [ADR-0125](decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | A representative program in the crucibles whose suspension cost tooling cannot make visible, as a reproducible measurement, or a proof conflict in Core's suspension rules |
| value semantics | identity | [ADR-0003](decisions/0003-value-semantics-inout.md), [ADR-0010](decisions/0010-memory-optimized-rc.md) | A reproducible measurement of a representative program, compared on a named machine with matching output and with profiles attributing the cost to value semantics rather than to the engine, where no number decides and the record that reopens the choice judges whether that cost is too much ([ADR-0176](decisions/0176-performance-numbers-are-information-not-doors.md)), or a security finding against `inout` exclusivity |
| ordinary-heap acyclicity | identity | [ADR-0032](decisions/0032-shared-acyclic.md), [ADR-0071](decisions/0071-identity-payloads-require-data.md), [ADR-0131](decisions/0131-identity-lives-in-an-owned-graph-domain.md) | A representative program whose identity structure an owned graph domain cannot express, or a security finding in the typed-handle discipline |
| progressive self-hosting | identity | [ADR-0127](decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | The A to B to C fixed point failing reproducibly on the retained seed at M4, or a security finding in the seed chain |
| dual FFI | identity | [ADR-0128](decisions/0128-there-are-two-foreign-boundaries.md) | A real library that neither the component boundary nor the generated native contract can bind (a failing program), or a security finding the checked native contract cannot express |
| authority defaults | baseline contract | [ADR-0129](decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | A security finding that open mode exercises authority a deployer did not grant at the OS boundary, or a sealed build that cannot be reproduced from its locked inputs |
| panic supervision | baseline contract | [ADR-0130](decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) | The never-resume half is identity and reopens only on a proof conflict in Core; the supervisor policies reopen on a failing crucible service that no policy contains |
| interface conformance | baseline contract | [ADR-0133](decisions/0133-an-interface-is-conformed-to-explicitly.md) | A crucible that explicit conformance cannot express without scope-dependent lookup, shown by a failing program |
| concurrency hierarchy | identity | [ADR-0135](decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | A representative service that tasks, values, moves, and actors cannot express without the expert shared-memory library, or a proof conflict with T5 |
| staged stability | baseline contract | [ADR-0126](decisions/0126-stability-is-earned-in-stages.md) | A pinned project that cannot be rebuilt reproducibly at its declared language level, or a migration the law's six rules cannot express |
| evidence vocabulary | identity | [ADR-0042](decisions/0042-theory-sequencing.md), [ADR-0125](decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | A retained record whose claim none of the six classes can state exactly (a proof conflict with the vocabulary itself) |
| owned graph domains | deferred | [ADR-0131](decisions/0131-identity-lives-in-an-owned-graph-domain.md) | Committed at M6; the class names delivery, not doubt. It moves earlier when a Gate 2 blocker needs it and reopens on a failing crucible program |
| transfer | baseline contract | [ADR-0132](decisions/0132-a-resource-may-move-between-tasks-atomically.md) | A proof conflict with T5 acyclicity, or a cancellation race the atomic handoff cannot close, shown by a failing test |
| systems numerics and bytes | baseline contract | [ADR-0134](decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | A grammar hazard found by the M1 bit-operator validation, or a failing algorithm-corpus program |
| queryable compiler | identity | [ADR-0035](decisions/0035-query-fn.md), [ADR-0110](decisions/0110-tool-protocol-state-and-query-schemas-are-one-contract.md) | A tool whose question the one semantic engine cannot answer at the precision the tool needs, shown by a failing test |
| one mechanism per job | identity | [ADR-0020](decisions/0020-simplicity-triple.md), [ADR-0066](decisions/0066-one-symbol-one-job.md) | Two accepted programs that need two spellings for one intent and read worse with one, judged against the corpus |
| owner-led evolution | identity | [ADR-0125](decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md), [GOVERNANCE.md](../GOVERNANCE.md) | Reopens at 1.0 on GOVERNANCE.md's own terms; before that, only a superseding record by the language owner |

The cross-feature interaction matrix and the unified failure-domain table live in
[design/interactions.md](design/interactions.md).

## Goals

Design goals: statically typed · aggressively inferred · memory-safe at the language
boundary · no shared mutable aliases in the current task model · pleasant to read · fast
enough for serious applications · capable of self-hosting its compiler · explicit about
dangerous effects and authority · easy to tool · portable (the bytecode VM, ahead-of-time native
via Cranelift, which is planned, and WebAssembly, which is designed and not built).

The language favors **simple source + sophisticated compiler** over sophisticated source +
simple compiler.

**Determinism is a scoped goal:** packages rebuild offline to the same identity on Linux, held with M2, and the reproducible
self-hosting fixed point is M4 work in the [program map](../ROADMAP.md#program-map), while
the current scheduler is reproducible under controlled inputs. Runtime behavior may vary
through declared host effects, including I/O, filesystem, environment, time, randomness,
network, and host behavior, and through concurrency. Swapping capability values is intended
to make traditionally hard testing, such as fake clocks and recorded network responses,
ordinary.

## Non-goals

Wizzy does not need to be: a kernel or firmware language; a pleasant replacement for every
use of Rust; a universal web language; a replacement for Python's scientific ecosystem; a
zero-runtime language; a proof-assistant language; or an AI-dependent language. It does
not need to beat optimized C++ in every workload or support every paradigm. An LLM is
**never** required to parse, compile, type-check, or execute a Wizzy program.

Wizzy does not need a global tracing collector, general `async` coloring, arbitrary
package install scripts, general operator overloading, or every abstraction mechanism
from Rust. The full deferred and refused lists, with the record that refuses each item,
are the roadmap subtraction in [ROADMAP.md](../ROADMAP.md).

The dependent-types line moved once and is worth stating exactly, because
[ADR-0036](decisions/0036-verification-dial.md) walked up to it: refinements over
decidable, quantifier-free predicates are **in**: `where`, `requires`, `ensures`, `spec`
functions, inferred and checked without a solver in the default build. Dependent types,
quantifiers, and Dafny-class proof authoring are **out**. A proposal that needs a
quantifier needs a superseding or amending ADR.

## What's already decided

Every foundational fork has been decided and recorded: [decisions/](decisions/) holds the
full set with rationale, and the [brief audit](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/brief-audit.md) audits the
original draft brief. This table lists the decisions, not what is built;
[STATUS.md](../STATUS.md) owns that. Headlines:

| Area | Decision |
| --- | --- |
| Bindings | `let` / `var` always required; immutable by default |
| Data model | Value semantics + explicit `inout`; no shared mutable aliasing by accident |
| Errors | `Result` + `try` prefix; panics for bugs, never resumed; a bug kills a fault domain and an explicit supervisor contains and reports it ([ADR-0130](decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)) |
| Loops | One shared mechanism with one spelling per intent: `for` iteration, pre-test `while`, infinite `loop`; plain `break`/`continue`; no do-while |
| Calls | UFCS: `a.f(b)` ≡ `f(a, b)`, methods and functions are one mechanism; optional labels + constant defaults; one name per first-parameter type; no string `+`; tuples minimal |
| Operators | Never run user code: arithmetic is built-in numeric; comparison is derived structural Eq/Ord; constants are top-level `let`; no `++` |
| Option sugar | `a ?? b` or-else and `?.` chaining (flattening); tuple assignment `(a, b) = (b, a)` |
| Concurrency | Colorless (no async/await); green tasks; `spawn` + structured `scope`; ordinary concurrency is tasks, values, moved resources, and actors, with multicore and synchronization power behind that model ([ADR-0135](decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)) |
| Strings | Always-on `{}` interpolation; tag prefixes hand structure to libraries |
| Effects | Machine-maintained `uses` clauses project authority; bare = authority-free, not referentially pure; a public `uses` is a compatibility ceiling and current exercise is reported separately ([ADR-0080](decisions/0080-uses-projects-nominal-captures.md)) |
| Authority | Compiler reports + whole-program launch allow-list; a permitted launch hands `main` an unforgeable root ([ADR-0123](decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md)); a conventional host runs open, audit, or restricted and a build runs sealed ([ADR-0129](decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)); attenuation and package approval are held with M2 on Linux |
| Memory | Compiler-optimized RC + reuse analysis (Perceus/Lean engine, Swift surface); the ordinary heap stays acyclic, and identity-rich structure lives in an owned graph domain with typed handles ([ADR-0131](decisions/0131-identity-lives-in-an-owned-graph-domain.md)) |
| Object model | Structs + ADTs + six structurally derived operation traits/bounds; no classes and no `impl` blocks; user interfaces are explicit ([ADR-0133](decisions/0133-an-interface-is-conformed-to-explicitly.md)) |
| Foreign code | Two boundaries: isolated, capability-enforced Wasm components and generated, contract-checked native C-ABI bindings; raw links stay refused ([ADR-0128](decisions/0128-there-are-two-foreign-boundaries.md)) |
| Numerics | Friendly `Int` and finite `Float` stay; complete fixed-width and `Uint` integers, `Byte`, `Bytes`, bit operators, explicit overflow modes, and raw IEEE floats are ordinary types ([ADR-0134](decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)) |
| Stability | Four stages; a baseline is declared, never created by a commit; every released breaking change follows the migration law ([ADR-0126](decisions/0126-stability-is-earned-in-stages.md)) |
| Self-hosting | Rust is stage 0; the production compiler and first-party tools close in Wizzy; a small foreign substrate may remain ([ADR-0127](decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md)) |
| Transfer | Eligible resources and exclusive capabilities move between tasks atomically, ownership and cleanup included; ordinary data keeps value semantics across tasks and expensive copies are visible ([ADR-0132](decisions/0132-a-resource-may-move-between-tasks-atomically.md)) |
| Interfaces | Explicit conformance with ordinary UFCS functions; coherence per package graph; requirements may carry authority ceilings; one error-conversion interface serves `try` ([ADR-0133](decisions/0133-an-interface-is-conformed-to-explicitly.md)) |

## Feature subtraction rubric

Every proposed feature is scored on nine rows before it earns a record, and
[CONTRIBUTING.md](../CONTRIBUTING.md) makes the score part of the proposal:

| Row | Question |
| --- | --- |
| Thesis contribution | Which research mechanism does it carry into practical leverage, and for whom? |
| Real-program demand | Which accepted program in this repository needs it? |
| Soundness surface | Which guarantee does it touch, and at what evidence class does that guarantee stand today? |
| Compiler complexity | What does the checker, engine, and formatter gain, in modules and in interactions? |
| Runtime trusted-base growth | What unsafe or foreign code does the runtime take on? |
| Interaction count | How many rows of [design/interactions.md](design/interactions.md) change? |
| Tooling burden | What must the queries, LSP, MCP, and formatter learn? |
| Migration cost | What does a pinned project experience under the migration law? |
| Deletion alternative | What library, tool, or existing mechanism serves instead? |

The closing question decides: **If Wizzy never ships this, does its reason to exist
materially weaken?** A "no" is a refusal. A "yes" still needs an accepted program.

**The gate runs both ways.** A new construct names what it removes, or says why nothing can go. At
each weekly sitting, shipped constructs answer the same closing question, starting with those no
accepted program uses; a "no" opens a removal record
([ADR-0183](decisions/0183-the-subtraction-gate-runs-both-ways-and-the-thesis-can-lose.md)).

## Rules for future iteration (human or AI)

When improving the design, do not merely add ideas. For every proposal: identify the
problem it solves; name at least two alternatives; compare prior art; estimate
implementation and programmer-facing complexity; determine inferability; place it in the
right layer (language / stdlib / tooling / runtime / ecosystem); describe interactions
with effects, memory, concurrency, capabilities, and AI tooling; propose a minimal
prototype; and state what evidence would justify keeping or deleting it. **Favor
deletion.** A feature with no accepted program cannot enter an active milestone.

## Research inspirations

Studied, not copied: **Rust** (enums, traits, matching), **Lean 4** (self-hosting on
optimized RC + borrow inference), **Koka** (effect typing, Perceus, functional-in-place),
**Swift** (value semantics + COW, `inout`, ownership evolution, structured concurrency),
**Pony** (reference capabilities, ORCA), **Austral** (linear types + capability security),
**Move** (resource types), **OCaml** (ADTs, inference, effect handlers), **Erlang/BEAM &
Gleam** (per-process isolation, lightweight concurrency), **Kotlin** (pragmatic syntax),
**Nim** (ARC/ORC), **Lobster** (invisible lifetime inference), **Goose** (lifetimes
inferred per reference root, compiler-assigned data stacks, inline variable-size layout),
**Hylo** (mutable value semantics, projections), **Inko** (escape analysis after inlining), **Scala Caprese** (capture
checking, effects *as* capabilities), **WebAssembly**, **MLIR** (multi-level IR),
**Cranelift**, and current AI-assisted-compiler research (typed holes, partial programs,
structured compiler interfaces).

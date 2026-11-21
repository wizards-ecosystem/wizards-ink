# Wizzy Vision

<!-- thesis:start -->
Wizzy is a frontier-first, human-first, evidence-bound programming language. Its job is to turn the strongest applicable results from modern programming-language research into practical leverage: more power, speed, safety, correctness, security, concurrency, and toolability, without making ordinary programmers carry the full complexity of those guarantees by hand. It is broadly applicable, with a center of gravity in durable backend and userland software: long-lived services, command-line tools, compilers, build and package tools, automation, local applications, data systems, and the userland of an operating system.

Readability is not the reason to choose Wizzy. It is a non-negotiable constraint on how Wizzy delivers technical power: the compiler carries the difficult, mechanically checkable reasoning while the programmer-facing model stays small, useful, and predictable. Human engineers receive the complete language, tooling, diagnostics, and documentation without any AI system; rich compiler facts also give coding agents less room to guess. Every claim about what the language guarantees names its evidence, and public wording never outruns the strongest retained evidence.
<!-- thesis:end -->

Wizzy is experimental and pre-release. Its design philosophy is **Simple source.
Sophisticated compiler.** It explores one connected contract:

- value semantics make ownership the ordinary case without lifetime syntax;
- structured concurrency keeps task lifetime and cancellation inside visible scopes;
- effects make important behavior available to compiler tools;
- authority is reported, narrowed at the whole-program launch boundary, and attenuated
  below the root into capability values, with scoped grants and package approval; that
  work is held with M2 on one Linux host ([declaration](declarations/m2.md)), and
  [STATUS.md](../STATUS.md) says where it stops.

## The bet

Wizzy bets that value semantics with no ownership syntax is enough: a durable service can be
written without annotating lifetimes, run fast enough that its authors never need them, and be
read by someone who can predict where it copies.

We expect to lose: `wzi run` to anything compiled, because it is a VM; compiled Wizzy to Rust and
C++ on peak speed and memory, because reference counts and copy-on-write cost something; to Go on
compile speed and library breadth; and on graph-heavy code until graph domains land. These losses
are published beside the wins, as comparisons on a named machine.

The bet is wrong if representative programs need ownership annotations to run acceptably, or if
readers cannot predict where copies happen.

The second bet is about coding agents. Because the compiler answers what can appear at a position,
what authority code holds and what a failed check means, an agent writing Wizzy reaches a correct
program that stays inside its authority more often, and in fewer repair turns, than the same agent
writing Python, TypeScript, Go or Rust. We expect to lose where a task leans on library knowledge,
because models have seen far less Wizzy. G-137 measures three areas on named hosts and models:
first-run check and test results, repair turns to a green run, and authority violations. The bet is
wrong if Wizzy leads the best of those languages in none of them.

## What the compiler carries

The compiler should understand types, side effects, resource ownership,
capabilities/authority, concurrency, mutation, failure, and data dependencies, while the
programmer writes almost none of that down.

> Humans should not have to prove mundane things the compiler can infer, and machines
> should not be trusted with things the compiler can prove.

The programmer sees a small program while the compiler sees
a richer, mechanically checkable model. Query answers such as "what can legally appear here?"
and "what authority can this function exercise?" serve human tools and generated edits
without making AI a dependency. Generated and human edits face the same contracts; passing
those contracts is not proof that either edit is correct.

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

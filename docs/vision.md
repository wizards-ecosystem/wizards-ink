# Wizzy Vision

> **Wizzy is a programming language for readable systems software. It combines value
> semantics, structured concurrency, inferred effects, explicit authority, and a
> query-oriented compiler in source intended to stay small and direct.**

Wizzy is experimental and pre-release. Its design philosophy is **Simple source.
Sophisticated compiler.** It explores one connected contract:

- value semantics make ownership the ordinary case without lifetime syntax;
- structured concurrency keeps task lifetime and cancellation inside visible scopes;
- effects make important behavior available to compiler tools;
- current authority can be reported and narrowed at the whole-program launch boundary;
- capability values, package approval, and runtime attenuation remain the v0.3 target.

## Core thesis

The compiler should understand types, side effects, resource ownership,
capabilities/authority, concurrency, mutation, failure, and data dependencies, while the
programmer writes almost none of that down.

> Humans should not have to prove mundane things the compiler can infer, and machines
> should not be trusted with things the compiler can prove.

This asymmetry is the product: the programmer sees a small program while the compiler sees
a richer, machine-checkable model. Query answers such as "what can legally appear here?"
and "what authority can this function exercise?" serve human tools and generated edits
without making AI a dependency. Generated and human edits face the same contracts; passing
those contracts is not proof that either edit is correct.

## Theory-first, adoption-agnostic

Recorded stance ([ADR-0023](decisions/0023-theory-first.md)): Wizzy does **not** chase
incumbents or market share. Success means: (1) a formally specified core with its
central guarantees **mechanically proven** ([design/formal.md](design/formal.md));
(2) code that is maximally readable to humans first and AI second; (3) every tool fully
serving an engineer who never touches AI: AI interfaces are *clients* of the compiler,
never dependencies; (4) a design that keeps building on the research frontier
(capture-set effects, mutable value semantics, Perceus-line memory, typed holes) rather
than averaging incumbent conventions. Adoption is welcome, never steering.

## Goals

Design goals: statically typed · aggressively inferred · memory-safe at the language
boundary · no shared mutable aliases in the current task model · pleasant to read · fast
enough for serious applications · capable of self-hosting its compiler · explicit about
dangerous effects and authority · easy to tool · portable (interpreter, bytecode VM,
WebAssembly, native via Cranelift).

The language favors **simple source + sophisticated compiler** over sophisticated source +
simple compiler.

**Determinism is a scoped goal:** reproducible builds remain a v0.4 gate, while the current
scheduler is reproducible under controlled inputs. Runtime behavior may vary through
declared host effects, including I/O, filesystem, environment, time, randomness, network,
and host behavior, and through concurrency. Swapping effect handlers is intended to make
traditionally hard testing, such as fake clocks and recorded network responses, ordinary.

## Non-goals

Wizzy does not need to: replace C for kernels or firmware; beat optimized C++ in every
workload; provide dependent types; run with zero runtime; support every paradigm; or make
AI mandatory for anything. An LLM is **never** required to parse, compile, type-check, or
execute a Wizzy program.

The dependent-types line moved once and is worth stating exactly, because
[ADR-0036](decisions/0036-verification-dial.md) walked up to it: refinements over
decidable, quantifier-free predicates are **in**: `where`, `requires`, `ensures`, `spec`
functions, inferred and checked without a solver in the default build. Dependent types,
quantifiers, and Dafny-class proof authoring are **out**. A proposal that needs a
quantifier needs a superseding ADR.

## What's already decided

Every foundational fork has been decided and recorded, see
[decisions/](decisions/) for the full set with rationale, and
[research/brief-audit.md](research/brief-audit.md) for the audit of the original draft brief. Headlines:

| Area | Decision |
| --- | --- |
| Bindings | `let` / `var` always required; immutable by default |
| Data model | Value semantics + explicit `inout`; no shared mutable aliasing by accident |
| Errors | `Result` + `try` prefix; panics for bugs, untracked |
| Loops | One shared mechanism with one spelling per intent: `for` iteration, pre-test `while`, infinite `loop`; plain `break`/`continue`; no do-while |
| Calls | UFCS: `a.f(b)` ≡ `f(a, b)`, methods and functions are one mechanism; optional labels + constant defaults; one name per first-parameter type; no string `+`; tuples minimal |
| Operators | Never run user code: arithmetic is built-in numeric; comparison is derived structural Eq/Ord; constants are top-level `let`; no `++` |
| Option sugar | `a ?? b` or-else and `?.` chaining (flattening); tuple assignment `(a, b) = (b, a)` |
| Concurrency | Colorless (no async/await); green threads; `spawn` + structured `scope` |
| Strings | Always-on `{}` interpolation; tag prefixes hand structure to libraries |
| Effects | Machine-maintained `uses` clauses project authority; bare = authority-free, not referentially pure |
| Authority | Current compiler reports + whole-program launch allow-list; capability values, package approval, and runtime attenuation are v0.3 |
| Memory | Compiler-optimized RC + reuse analysis (Perceus/Lean engine, Swift surface) |
| Object model | Structs + ADTs + six structurally derived operation traits/bounds; user-defined traits are deferred; no classes |

## Evaluation criteria

Every future feature is judged against:

1. **Human usability**: is ordinary code easy to understand?
2. **AI usability**: can a coding agent determine what's legal without guessing?
3. **Compiler inference**: can the compiler infer this instead of requiring annotation?
4. **Safety**: what class of bugs becomes impossible?
5. **Toolability**: can IDEs and analyzers understand it?
6. **Performance**: what runtime/compile-time cost does it add?
7. **Complexity budget**: how much language/compiler complexity does it add?
8. **Composability**: does it interact cleanly with existing features?
9. **Escape hatch**: can advanced users override when necessary?

## Rules for future iteration (human or AI)

When improving the design, do not merely add ideas. For every proposal: identify the
problem it solves; name at least two alternatives; compare prior art; estimate
implementation and programmer-facing complexity; determine inferability; place it in the
right layer (language / stdlib / tooling / runtime / ecosystem); describe interactions
with effects, memory, concurrency, capabilities, and AI tooling; propose a minimal
prototype; and state what evidence would justify keeping or deleting it. **Favor
deletion.**

## Research inspirations

Studied, not copied: **Rust** (enums, traits, matching), **Lean 4** (self-hosting on
optimized RC + borrow inference), **Koka** (effect typing, Perceus, functional-in-place),
**Swift** (value semantics + COW, `inout`, ownership evolution, structured concurrency),
**Pony** (reference capabilities, ORCA), **Austral** (linear types + capability security),
**Move** (resource types), **OCaml** (ADTs, inference, effect handlers), **Erlang/BEAM &
Gleam** (per-process isolation, lightweight concurrency), **Kotlin** (pragmatic syntax),
**Nim** (ARC/ORC), **Lobster** (invisible lifetime inference), **Scala Caprese** (capture
checking, effects *as* capabilities), **WebAssembly**, **MLIR** (multi-level IR),
**Cranelift**, and current AI-assisted-compiler research (typed holes, partial programs,
structured compiler interfaces).

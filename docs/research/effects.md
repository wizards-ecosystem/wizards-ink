# Research: Effects — Adversarial Stress-Test of Dial 3

Date: 2026-08-23 · Status: findings adopted via
[ADR-0018](../decisions/0018-research-pass-refinements.md) · Normative text:
[design/effects.md](../design/effects.md)

## A. Findings

### 1. Implicit effect polymorphism — soundness, decidability, crack points

**Koka** infers row-polymorphic effects Hindley-Milner-style; lambdas carry body effects,
and `map` gets `(a -> e b, list<a>) -> e list<b>` without user syntax in the common case.
Inference is sound and decidable, but Leijen notes users *routinely annotate* with
closed, more restrictive types because inferred rows leak variables (`<exn,div|e>`) into
every public signature and error message ([Koka paper](https://arxiv.org/abs/1406.2061)).
**Flix** replaced rows with Boolean/set effect formulas precisely because rows cause
"effect poisoning"; its HOFs are explicitly effect-polymorphic in source:
`def map(f: a -> b \ ef, l: List[a]): List[b] \ ef` — the effect variable is *written*
([Flix OOPSLA'20](https://cs.au.dk/~magnusm/papers/oopsla20/paper_b.pdf)). Set semantics
with sound *and complete* inference under higher-rank polymorphism was only solved in
2025 ("[Deciding not to Decide](https://arxiv.org/abs/2510.20532)") — rank-1 set-based
inference is a solved, decidable problem.

**Where every language forces annotations:** Unison's `A -> B` means "infer some
existential e," producing notoriously confusing ability-check errors. **Effekt** makes
all functions second-class ("blocks") so effect polymorphism is free — but first-class
functions must be **boxed** with their capability set written in the type
([Effekt OOPSLA'20](https://dl.acm.org/doi/10.1145/3428194)). **Scala Caprese**: storing
closures in fields requires boxing; annotations concentrate at data boundaries
([Capturing Types, TOPLAS](https://dl.acm.org/doi/10.1145/3618003)). **OCaml 5** ducked
entirely: untyped effects, runtime `Effect.Unhandled` crashes, widely criticized.

**Conclusion:** rank-1 implicit effect polymorphism for *directly-passed* function
arguments is sound and proven (Koka). The universal crack: **functions that escape into
data or across abstraction boundaries** — stored closures, fields, trait methods,
returned closures. Every surveyed language forces syntax exactly there.

### 2. Effects in data

A monotype `fn(Int) -> Int` in a struct field must mean *something*: Koka function types
always carry an effect component; Flix bare arrows in types default to **pure**, with
`\ ef` written when impure; Effekt/Caprese require box types listing capabilities. An
effectful `fn` flowing through generic `T` is invisible to the effect system unless the
*type* carries the effect. Wizzy cannot avoid giving function **types** an effect
component; the only question is the default for a bare-written type.

### 3. Machine-maintained signatures — precedent and failure modes

Precedents: Python autotyping, TypeScript migration codemods, Facebook codemod, Rust
`cargo fix`. The closest structural precedent is **F# signature files**, a cautionary
tale: `.fsi` files "get out of sync quite rapidly"
([dotnet/fsharp #13215](https://github.com/dotnet/fsharp/issues/13215)). Failure modes to
plan for: (a) **diff noise** — one leaf function gaining `net` rewrites every transitive
caller's signature; (b) **merge conflicts** on `uses` lines; (c) **annotation blindness**
— reviewers stop reading machine-written clauses, destroying the audit value; (d)
formatting churn. Working mitigations: deterministic canonical ordering (gofmt lesson),
semantic merge drivers, CI failing on stale clauses.

### 4. Handlers vs capability values for mocking

Koka compiles handlers via evidence vectors with "significant runtime overhead" needing
heavy optimization ([Generalized Evidence Passing, ICFP'21](https://xnning.github.io/papers/multip.pdf)).
Effekt's capability-passing style shows the cheap path: when handlers are
tail-resumptive (call `resume` exactly once, in tail position), a "handler" is just a
record of functions — a capability value — with zero continuation machinery. Zig 0.16's
`std.Io` demonstrates the degenerate-but-sufficient version: pass an interface value,
swap it in tests. **Test mocking of fs/net/time/random is always tail-resumptive** — a
fake clock never needs to capture a continuation. Multi-shot continuations are *poison*
for Perceus + non-atomic refcounting (continuation capture duplicates stack references).

### 5. The `suspend` effect and back-door coloring

No shipping language tracks suspension as an inferred effect. Kotlin's `suspend` is an
explicit color; Go/Loom track nothing; Zig's 2026 `Io`-parameter design revives a
parameter-shaped color. The precise analysis: **a tracked-and-displayed effect is a color
by definition** — it propagates to callers and appears in signatures. What rescues Wizzy
is that the color is cheap in both directions: calling a suspending fn from a
non-suspending one requires no syntax, no wrapper, no await — nothing changes at the call
site. The residual coloring pressure lands at higher-order boundaries and stored
functions (a `List<fn() -> Unit>` of callbacks: may they suspend?) and trait methods (the
Rust keyword-generics quagmire). One more danger: with green threads nearly every I/O
function suspends, so `uses fs.read, suspend` is a tautology that doubles diff churn for
zero audit value.

### 6. Purity as absence — gotchas

Haskell's unmarked purity needed escape hatches that are lies (`unsafePerformIO`,
`Debug.Trace.trace` — "not referentially transparent" but indispensable). Koka's `total`
tracks `exn`/`div` with a deliberately *local* termination checker. Implications: panics
untracked → "pure" fns can abort (fine); divergence untracked (correct — Koka's `div`
inference is its most-complained-about feature); allocation untracked (fine under
Perceus); **debug logging needs a sanctioned effect-exempt intrinsic** or every debugging
session starts an autofixer cascade rewriting twenty signatures.

## B. Cracks found

1. **Bare function types in data are ambiguous** — pure-by-default silently bans
   effectful callbacks; effect-open-by-default destroys "bare = purity proof." Either way
   forces effect syntax at the first stored closure.
2. **Trait methods pre-commit effects** — either the trait declares an effect budget or
   effectful impls are rejected; no surveyed language solves this without syntax.
3. **`suspend` in clauses is a redundant color** — tautological under green threads.
4. **Autofix cascades create review blindness and merge storms** (F# `.fsi` amplified).
5. **HOFs' bare-looking signatures are poly, not pure** — "bare = pure" misleads unless
   the parameter-position exception is documented loudly.
6. **Returned closures**: the effect must live in the return *type*, not the `uses`
   clause — clause-only tracking is unsound here.
7. **Debug tracing** mutates signatures without an exemption.

## C. Recommendations (adopted)

1. **Function types get an optional effect component with pure-as-default**:
   `fn(Int) -> Int` is pure; `fn(Int) -> Int uses net` when stored/returned effectfully.
   Bare `fn` **parameter** types alone are implicitly effect-polymorphic; bare `fn` in a
   struct field or return type means pure. Document the asymmetry loudly (Flix's exact
   rule, proven livable).
2. **Trait methods may carry `uses` bounds** on their declarations; don't pretend traits
   escape annotation.
3. **`suspend`: track internally, never display.** Derivable (any blocking effect ⇒
   suspend); displaying it recreates Kotlin's color with extra churn. Provide
   `@nosuspend` as the rare opt-in *restriction* for latency-critical contexts.
4. **Mocking via capability values (tail-resumptive), not delimited-continuation
   handlers.** `effect fs` generates a capability record; tests install a fake with
   `with fs = FakeFs { ... } { body }`. Multi-shot handlers stay out permanently;
   generators arrive via green-thread coroutine syntax instead.
5. **Autofix hygiene**: canonical sorted formatting; `uses fs` rollup when all
   sub-effects present; semantic merge driver for `uses` lines shipped with the
   toolchain; CI distinguishes effect-*added* (human ack, like a lockfile) from
   effect-*removed* (auto-clean).
6. **Purity fine print**: bare = "no declared effects" (not totality); panics/divergence/
   allocation untracked; blessed `debug.trace` intrinsic, effect-exempt, flagged in
   release builds.

## D. Sources

Koka: [arxiv 1406.2061](https://arxiv.org/abs/1406.2061), [book](https://koka-lang.github.io/koka/doc/book.html), [discussion #121](https://github.com/koka-lang/koka/discussions/121) ·
Flix: [OOPSLA'20](https://cs.au.dk/~magnusm/papers/oopsla20/paper_b.pdf), [effect polymorphism](https://doc.flix.dev/effect-polymorphism.html) ·
Decidability: [Deciding not to Decide](https://arxiv.org/abs/2510.20532) ·
Unison: [abilities in function types](https://www.unison-lang.org/docs/language-reference/abilities-in-function-types/), [issue #5688](https://github.com/unisonweb/unison/issues/5688) ·
Effekt: [Effects as Capabilities](https://dl.acm.org/doi/10.1145/3428194), [capability-passing](https://ps.informatik.uni-tuebingen.de/publications/schuster20capability.pdf) ·
Caprese: [Capturing Types](https://dl.acm.org/doi/10.1145/3618003), [Scala CC docs](https://docs.scala-lang.org/scala3/reference/experimental/cc.html) ·
OCaml 5: [manual](https://ocaml.org/manual/5.5/effects.html), [typed-effects status](https://discuss.ocaml.org/t/whats-the-status-of-typed-effects/18439) ·
Handlers cost: [Generalized Evidence Passing](https://xnning.github.io/papers/multip.pdf) ·
Machine-maintained sigs: [autotyping](https://pypi.org/project/autotyping/), [F# #13215](https://github.com/dotnet/fsharp/issues/13215) ·
Coloring: [Elizarov](https://elizarov.medium.com/how-do-you-color-your-functions-a6bb423d936d), [Zig colorblind](https://kristoff.it/blog/zig-colorblind-async-await/), [coloring inevitable](https://blog.ivnj.org/post/function-coloring-is-inevitable) ·
Purity: [System.IO.Unsafe](https://web.mit.edu/cfox/share/ghc-6.6.1/html/libraries/base/System-IO-Unsafe.html), [Debug.Trace](https://web.mit.edu/cfox/share/ghc-6.6.1/html/libraries/base/Debug-Trace.html)

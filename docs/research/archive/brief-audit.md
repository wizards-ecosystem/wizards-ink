# Audit of the Original Draft Brief

> **Archived 2026-09-06.** A closed audit, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

The initial Wizzy design brief (ChatGPT-generated, 2026-08) was directionally strong but
contained contradictions, semantic holes, and sequencing errors. Two independent reviews
(the maintainer-side analysis and a dedicated review pass) converged on the defects
below. Section numbers (§) refer to the original brief. **Every defect is resolved** — no
open questions remain; resolutions link to the governing decision record.

## Ranked defects and resolutions

**1. The example corpus couldn't run on the MVP.** §46's required interpreter examples
(parallel requests, effect declarations, capability restrictions, HTTP service) used
features §36–§38 deferred by one to three milestones; §5's pipeline listed effect
checking §36 excluded. → Corpus split into runnable `examples/v0.1/` and normative
sketches `examples/future/` ([ADR-0016](../../decisions/0016-corpus-split-and-gates.md)).

**2. Value vs. reference semantics unspecified** — the largest semantic hole; nothing
defined what assignment does, making §7's "semantics don't depend on backend" vacuous.
→ Value semantics everywhere + explicit `inout`
([ADR-0003](../../decisions/0003-value-semantics-inout.md),
[spec/02](../../spec/02-bindings-and-mutation.md)).

**3. Generics missing from the MVP that requires them.** §36 shipped `Result`/`Option`/
lists without listing generics; §40 left the whole strategy open. → Restricted generics
in v0.1; monomorphization decided for compiled backends; Option/Result are ordinary
prelude enums ([ADR-0012](../../decisions/0012-generics-in-v01.md)).

**4. Four overlapping authority mechanisms** (effect labels, capability values,
`allow`/`deny` blocks, hand-written manifests) with undefined relationships — §16's own
example was redundant. → One-job-per-layer model; `allow`/`deny` deleted from the
language; manifests derived ([ADR-0009](../../decisions/0009-layered-authority.md),
[design/authority.md](../../design/authority.md)).

**5. Binding syntax self-contradiction + no termination rules.** §9 used bare
`dx = ...`, §10 used `let` (and a semicolon); the examples used an ambiguous two-space
separator; newline rules were absent. → `let`/`var` always required
([ADR-0002](../../decisions/0002-let-var-bindings.md)); newline termination + continuation
rules ([ADR-0014](../../decisions/0014-newline-termination.md), [spec/01](../../spec/01-lexical.md)).

**6. Bytecode-VM-first vs interpreter-first contradiction, and no v0.1 memory story.**
§7/§36 vs §46 disagreed on step one; RC arrived in v0.2 leaving v0.1 undefined. →
Interpreter first ([ADR-0011](../../decisions/0011-interpreter-before-vm.md)); v0.1 memory is
an explicit host-`Rc` placeholder with no semantic weight
([design/memory.md](../../design/memory.md)).

**7. Integer/float semantics unspecified** (no width, overflow, division rules; §28 used
an undeclared `UInt`). → 64-bit trap-on-overflow `Int`, IEEE f64 `Float`, no implicit
mixing; sized types deferred to FFI ([ADR-0013](../../decisions/0013-numeric-semantics.md)).

**8. String interpolation used but never specified**, and it secretly depended on a
display protocol the MVP lacked; §11 vs §40 also contradicted each other on whether
traits were decided. → Always-on `{}` + format specs, compiler-known display for v0.1
built-ins, retargeting onto `Show` in v0.2; object model settled as structs+traits+ADTs
([ADR-0006](../../decisions/0006-string-interpolation.md),
[ADR-0015](../../decisions/0015-object-model.md)).

**9. Async-as-effect vs `task`/`await` syntax vs MVP exclusions** described three
timelines for one feature. → Colorless concurrency decided now (`spawn`/`scope`,
suspension as inferred effect); tasks land v0.2; no concurrency in v0.1; parallel
examples moved to the future corpus ([ADR-0005](../../decisions/0005-colorless-concurrency.md)).

**10. Two uniqueness systems with no boundary** (explicit `resource` vs inferred
uniqueness). → `resource` = semantic contract (may error), inference = invisible
optimization (never errors); cleanup ordering + panic behavior specified
([design/resources.md](../../design/resources.md)).

## Secondary defects and resolutions

**11. `throw` in the effect list** contradicted the Result-for-recoverable /
panic-for-bugs model — nearly every function would carry it. → Removed; panics are
untracked aborts ([spec/07](../../spec/07-errors.md)).

**12. Error-propagation syntax left "open"** while the corpus required it. → `try`
prefix ([ADR-0004](../../decisions/0004-try-prefix-errors.md)).

**13. "Fully deterministic" filed under Non-Goals** and colliding with
`random`/`time`/`net` effects. → Rescoped as a goal: reproducible builds; runtime
nondeterminism only via declared effects ([vision.md](../../vision.md)).

**14. Control flow absent from the MVP list** even though §44/§46 examples needed loops.
→ Explicitly in v0.1: `if`/`match` as expressions and one lowered loop mechanism with
canonical `for`/`while`/`loop` intent spellings and plain `break`/`continue`; no do-while
([spec/04](../../spec/04-expressions-and-control-flow.md),
[ADR-0117](../../decisions/0117-one-spelling-per-loop-intent.md)).

**15. `ai.ask<Category>(...)` implied runtime reflection §27 restricted**, and `ai` as a
built-in effect contradicted §20's AI-as-library stance. → Effects are
library-extensible (no built-in list; `effect ai` is declared by the AI library); tag
schemas derive from compile-time introspection at monomorphization
([design/effects.md](../../design/effects.md)).

**16. Self-hosted parser scheduled before its foundations.** §38 put it ahead of the
unresolved memory/generics questions. → Self-hosting gated on the memory model surviving
a full stable version ([ADR-0016](../../decisions/0016-corpus-split-and-gates.md),
[ROADMAP.md](../../../ROADMAP.md)).

**17. No v0.1 stdlib inventory** — "basic modules" + `import http` with nothing defined,
and inconsistent std-vs-bare naming. → v0.1 inventory specified; std always
`std.`-qualified; `http`/`json` are v0.2 ([spec/09](../../spec/09-modules.md)).

**18. `assert` appeared in §32 undefined.** → Defined as a general builtin statement
(panics on false, always evaluated), usable outside tests
([spec/07](../../spec/07-errors.md)).

## What the draft got right (kept)

Simple-source/sophisticated-compiler thesis; immutable-by-default; Result/Option over
exceptions; no null; effects + capabilities as first-class compiler knowledge;
AI-as-effectful-library, never a language dependency; the queryable compiler and typed
holes; diagnostics as data; small stdlib-first philosophy; "design from programs inward";
the research reading list; and the discipline of demanding evidence before features —
which this audit applied to the draft itself.

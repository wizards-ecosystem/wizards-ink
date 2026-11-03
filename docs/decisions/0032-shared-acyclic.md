# ADR-0032: `Shared<T>` Is Acyclic by Type, and `fip` Is Inferred

- Status: accepted; payload rule made concrete by
  [ADR-0071](0071-identity-payloads-require-data.md)
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (`deterministic` scopes no longer exist to exclude `Shared<T>` from)
- Date: 2026-08-24
- Extends: [ADR-0010](0010-memory-optimized-rc.md), amends [ADR-0018](0018-research-pass-refinements.md)
- Superseded in part by: [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) (the regions posture: identity lives in an owned graph
  domain with typed handles; the acyclic heap, `Shared<T>: Data`, and no collector stand)
- Amended by: [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) (`Shared<T>` follows the ordinary concurrency model after the first
  public preview)

## Problem

Wizzy reference-counts and has no garbage collector, by identity rather than by
optimization. Reference counting has exactly one hole: a cycle's counts never reach
zero, and the memory is gone forever.

Wizzy's answer has always been that cycles cannot happen — under value semantics a value
cannot contain itself, so the heap is a DAG and RC is a *complete* collector. That claim
is currently `assumed`. The Perceus line assumes it too: the PLDI 2021 soundness and
garbage-freedom theorems are stated for cycle-free programs, with cycles deferred to
future work. No mechanized "acyclicity by construction" theorem exists for any full
language.

The only route to a cycle in Wizzy is a `Shared<T>` that can reach itself — canonically
a closure held in a `Shared` that captures that same `Shared`. `Shared<T>` does not
exist yet, which made this the last moment to decide it cheaply.

[design/memory.md](../design/memory.md) sketched the opposite answer: allow cycles, add
`Weak<T>`, and ship a debug-mode Bacon-Rajan detector that compiles out of release
builds. This ADR replaces that sketch.

## Decision

**`Shared<T>` requires `T: Data`. A cycle is not representable, so the theorem holds
without an asterisk.** [ADR-0071](0071-identity-payloads-require-data.md) gives the
shared structural boundary a public name and applies it to the identity stores that
already ship.

```wzi
Shared<Config>                    // fine
Shared<Map<String, Int>>          // fine
Shared<Node>                      // error[shared-nested] when Node holds a Shared
```

- The rule is structural and checked like any other type bound: a `Shared<T>` is legal
  exactly when `T`'s transitive shape contains no function, resource, `Task`, `Channel`,
  `Shared`, or actor reference. The diagnostic names the component that crosses the
  boundary.
- **`Weak<T>` is removed from the design.** It exists only to break cycles, and there
  are none.
- **No cycle collector, ever** — not in release, not in debug, not as an escape hatch.
  That is the identity claim, and this is what makes it true rather than aspirational.
- **The acyclicity theorem joins the Lean track**: *the safe fragment ⇒ every heap is a
  DAG ⇒ RC is complete.* Its boundary is stated with it — recursive closures compile via
  top-level references, so no heap knots; a component's own heap
  ([ADR-0026](0026-interop-components.md)) is its own, and values crossing the boundary
  are copied rather than shared.

**`fip` is inferred, displayed, and assertable.**

```wzi
fn reverse(xs: List<Int>) -> List<Int> fip
```

- Whether a function is *fully in place* — allocating nothing, reusing what it
  deconstructs — is computed by the memory engine anyway. It is surfaced exactly like a
  `uses` clause ([ADR-0008](0008-effects-dial-3.md)): inferred bottom-up, rendered in
  signatures and on hover, written for you by `wzi fix`.
- Writing it makes it a **promise**: the compiler holds the function to it, and a change
  that starts allocating is an error at the signature rather than a silent regression.
- Koka ships `fip`/`fip(n)` as keywords the programmer writes. **A 2026-08 search found
  no language that infers and displays it** ([review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/review-2026-08-24.md) — a search,
  not a proof of absence). That is the same inversion Dial-3 makes for effects, applied to
  allocation.
- Enforcement is observable only on a compiled backend, so it is specified now and
  enforced on the bytecode VM and Cranelift — never on the tree-walker, which cannot
  honor it.

## Why acyclic-by-type, given the loss

The rule rules out shared graphs — a genuine restriction, and the reason the alternatives
were considered.

- **The debug detector keeps expressiveness and loses the claim.** "RC is complete"
  becomes "RC is complete unless you did that," a release build leaks silently, and the
  language grows `Weak<T>` — a second mechanism whose only job is repairing the first
  one. It is also two behaviours for one program, which is exactly the kind of
  debug/release divergence that makes a guarantee untestable.
- **Regions are powerful and are a second memory model.** Verona-style regions (OOPSLA
  2023; Pyrona, PLDI 2025) confine cycles and free them at teardown, and they are
  genuinely the right answer for shared graphs. They are also a whole second story about
  ownership layered on the first, which is not simple. Recorded as **the researched
  growth path**: if shared graphs turn out to be needed, regions are how, and the global
  theorem survives as a statement about the regionless fragment.
- **What `Shared` is actually for is covered.** Caches, configuration, broadcast state,
  counters — none of them are graphs. The restriction bites a case that has not appeared.

## Consequences

- [design/memory.md](../design/memory.md)'s cycle section is superseded: no `Weak<T>`, no
  debug detector, no ORC-style root-index slot in the `Shared` header.
- `Shared<T>` is excluded from the liveness theorems ([ADR-0031](0031-liveness.md)) and
  from `deterministic` scopes, which is now one consistent story rather than three
  exceptions.
- `fip` is new signature syntax, and it is the second machine-maintained clause. The
  rendering rules follow `uses`: shown when true, written by `wzi fix`, an error when
  asserted and false.
- A linear allocation-bound tier (`alloc O(n)`) is **declared future scope**; full
  polynomial resource analysis stays out ([the decision index](README.md)).

## Revisit if

A real program needs a shared graph — a cache with back-references, a scene tree, an
observer network that genuinely cannot be expressed as indices into a `Shared<Map>`.
That is the evidence that promotes regions from growth path to design, in a superseding
ADR. It is not evidence for a cycle collector, which stays refused.

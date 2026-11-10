# ADR-0026: The Foreign Boundary Is a Capability Boundary
- Amended by: [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md) (a component's authority is reported `component-enforced`, not asserted `proved`) and [ADR-0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md) (the class is a set every surface renders)

- Status: accepted; information-flow behavior at opaque components amended by
  [ADR-0084](0084-information-flow-is-not-authority.md)
- Date: 2026-08-24
- Extends: [ADR-0009](0009-layered-authority.md)
- Superseded in part by: [ADR-0128](0128-there-are-two-foreign-boundaries.md) (the component-only rule: generated contract-checked
  native C-ABI bindings are a second boundary; components stay the isolated one)

## Problem

Wizzy can do exactly what its standard library does. Reaching anything else means
calling code written in another language, and nothing decided what that boundary is.

The safety *treatment* of foreign code was already sketched — dirty-scheduling budgets
([design/concurrency.md](../design/concurrency.md)), `caps.unsafe` gating, ⊤-authority
manifests ([design/authority.md](../design/authority.md)). All three are consolation
prizes. They describe how to live with a hole rather than how not to have one.

The hole is specific and it is not small. `wzi capabilities` proves what a program can
do because the compiler sees every line. Three separate guarantees stop where that
visibility stops:

| Guarantee | At a linked foreign call |
| --- | --- |
| Derived authority manifest | degrades from **proved** to **asserted** |
| Simulation adequacy ([ADR-0030](0030-deterministic-simulation.md)) | stops; foreign effects are unmediated |
| Noninterference ([ADR-0033](0033-information-flow.md)), itself not yet `specified` | stops; foreign data is unlabelled |

Every language answers this by borrowing a host — Gleam on Erlang, Mojo on Python, Zig
on C — and every one of them accepts the hole, because a linked call *is* the hole:
foreign code enters the address space and is trusted with everything in it.

## Decision

**Foreign code is a WebAssembly component, instantiated with exactly the imports it is
handed. There is no linking boundary in Wizzy.**

```wzi
component sqlite {
    import fs.read as read  // this, and nothing else
    fn open(path: String) -> Result<Handle, Error>
}
```

- A component's authority is **what was passed to it**, enforced by the boundary rather
  than asserted by a declaration. A component that was not handed `net` cannot reach the
  network — not because it promised not to, but because there is nothing there to call.
- **The manifest stays proved.** A component's effects are the imports it was
  instantiated with, which the compiler knows exactly. `wzi capabilities` has no
  asserted category, because nothing asserts.
- **The theorems do not stop.** Simulated capabilities ([ADR-0030](0030-deterministic-simulation.md))
  can be passed to a component in place of real ones, so foreign code is inside the
  simulation rather than outside it. Flow labels ([ADR-0033](0033-information-flow.md))
  are enforced at the boundary, so a component that receives `secret` data cannot export
  it to a `public` sink.
- **Values cross by the canonical ABI.** `String`, `List<T>`, `Option<T>` and
  `Result<T, E>` have direct component-model representations; a foreign handle crosses
  as an opaque resource, which the component model and Wizzy already agree is linear.

**This unifies with the Wasm backend rather than competing with it.** Wizzy compiles to
a component ([ROADMAP](../../ROADMAP.md), v0.3), so a Wizzy program *is* a component that
composes with components. One story: everything is a component, composition is how
authority flows, and the language's model and its deployment model are the same model.

**The standard library's minting core is not affected.** `std.fs` and `std.net` call
native primitives inside the runtime ([ADR-0028](0028-stdlib-scope.md)). That is the
VM's implementation, not foreign interop — it is the trusted computing base by design,
and it is where authority is minted rather than passed.

## What this costs, honestly

- **Fine-grained calls are slow.** A component call is not a function call. Code that
  crosses the boundary a million times in a loop will feel it, and the answer is to move
  the loop rather than to add a faster boundary.
- **The tooling is young.** WASI and the component model are moving; the toolchain will
  chase them for a while.
- **A Wasm runtime is embedded in the toolchain.** For a Rust stage-0
  ([ADR-0001](0001-rust-stage0.md)) that is a crate; for a self-hosted compiler it is a
  component, which is consistent.
- **The ecosystem is smaller than C's or Rust's.** A Rust crate reaches Wizzy by being
  compiled to a component — which is a supported, ordinary thing to do, and one step
  more than linking it.

That last cost is an adoption cost, and it is knowingly accepted. The goal is the best
language, not the most immediately populated one — and a hole in the authority model is
permanent in a way an ecosystem gap is not.

## Consequences

- `caps.unsafe` and the ⊤-authority manifest category are **removed** from
  [design/authority.md](../design/authority.md). They existed to describe the hole.
- A component declaration is checked like a signature: its imports are effects, and a
  call to it carries them into the caller's `uses` clause by ordinary inference.
- Component instantiation is where a capability is *narrowed* rather than minted, which
  makes it the first real user of the attenuation API ([ADR-0009](0009-layered-authority.md)).
- The corpus gate: an acceptance example that instantiates a component with a narrowed
  capability, calls it, and shows the manifest naming the component's authority as
  proved.
- **Nobody has built this.** Capability-safe interop where the language's own authority
  proof extends through foreign code is, as far as the 2026 record shows, unclaimed.

## Revisit if

Component-model overhead proves fatal for a use case that genuinely matters and cannot
be restructured — at which point the question is whether a linked escape hatch is worth
reintroducing the hole, and the answer is written down with the measurement that forced
it, not assumed.

**Amended 2026-11-09.** "The manifest stays proved" (Decision, second bullet) is read as follows, resolving C13. The compiler proves what the callables handed to a component can do, because they are Wizzy. It does not prove what the guest cannot do; the boundary enforces that by handing it nothing else. A component's authority is therefore reported `component-enforced`, not `proved`, on every surface ([ADR-0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md)), and the component is instantiated with Wizzy callables as [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md) decides. The simulation sentence stands: those callables are replaced by construction.

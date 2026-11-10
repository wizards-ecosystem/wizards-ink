# ADR-0009: One-Job-Per-Layer Authority Model

- Status: accepted (amended by ADR-0018)
- Amended by: [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (attenuation is a module function, not a method)
- Date: 2026-08-23

## Problem
The draft carried four overlapping security mechanisms — effect labels, capability
values, in-language `allow`/`deny` blocks, and hand-written package manifests — with no
defined relationships (its own example `fn deploy(app, cloud: CloudAccess) uses net`
shows the redundancy).

## Decision
One job per layer: **effects** (compile time) prove what code *can* do; **capabilities**
(run time) are plain unforgeable values — the only source of authority, injected as the
root capability into `main`, attenuated by ordinary methods, no ambient authority;
**launch flags** (`wzi run --allow ...`) shrink the root capability — the `allow`/`deny`
language blocks are deleted; **manifests** are *derived* by `wzi capabilities` from the
effect system and shown as approval diffs at install — never hand-written. Mandate: keep
it state-of-the-art, clean, simple (object-capability discipline: E/Pony/Austral; Scala
Caprese "effects as capabilities").

## Rationale
Each layer answers one question and composes with the next; no mechanism duplicates
another. Derived manifests cannot lie. Capability-as-value needs zero new syntax and
makes plugin/AI-code sandboxing structural rather than policed.

## Revisit if
v0.3 implementation shows capability-threading ergonomics hurt ordinary programs — the
tuning knob is implicit-parameter sugar for cap arguments, not reintroducing ambient
authority.

**Amended 2026-11-09.** [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) fixes the spelling this record left open: a capability is a value its minting module narrows with a function overloaded on its first parameter (`fs.read_only(caps, path)`), so "attenuated by ordinary methods" reads as ordinary functions, and `caps.with` leaves the design. The one job per layer and the root capability stand.

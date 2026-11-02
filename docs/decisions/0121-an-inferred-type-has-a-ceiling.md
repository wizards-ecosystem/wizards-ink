# ADR-0121: An Inferred Type Has a Ceiling

- Status: accepted
- Extended by: [ADR-0177](0177-three-kinds-of-compiler-limit.md) (the ceiling is one program limit among several)
- Date: 2026-09-03
- Extends: [ADR-0029](0029-marked-core.md),
  [ADR-0047](0047-diagnostics-are-answerable.md)

## Problem

The parser bounds how deeply a program may be **written**: `MAX_NESTING` is 256, applied to
blocks, expressions, patterns, types and `if` chains, and a file that exceeds it gets
`nesting-limit`. The checker had no equivalent bound on what a program may **infer**, and
the two are not the same thing, because a type can grow faster than the source that builds
it.

`Ty` is a fully expanded owned tree with no sharing. Each of these lines names a pair of the
line before, so the inferred type doubles every line:

```wzi
let v0 = 1
let v1 = (v0, v0)
let v2 = (v1, v1)
```

Twenty-two of them is a 518-byte file. Measured on a release build it took 92 seconds to
check; twenty-four did not finish in 100. On a debug build the same 518 bytes reached
8.3 GB resident in 33 seconds and then died with no diagnostic and no panic message. A
silent process death under memory pressure is not a refusal, and every consumer
inherited it: `wzi check`, `run`, `test`, `build`, an editor's LSP session, an agent-supplied
buffer through `wzi mcp`, and CI.

So the toolchain refused a deeply written program and accepted a deeply inferred one.

## Decision

**An inferred type may have at most 512 nodes, counted through bindings.** Over that, the
type is refused with `type-size-limit` and becomes a mark.

The ceiling is charged at the two places a type can grow faster than the source that builds
it, and nowhere else:

- **A binding.** `let v = (u, u)` makes a type twice the size of what `u` names, from a
  line of constant length. The growth compounds through the name.
- **A call's result.** `fn pair<T>(x: T) -> (T, T)` doubles whatever it is handed, so
  `pair(pair(pair(...)))` doubles per level from source that grows five characters a level.
  Charging the result covers argument and return position too, since both reach the ceiling
  through a call.

Every other expression's type is at most a constant larger than its parts', so its size is
bounded by the source that writes it and needs no charge.

Those two are not a list of the sites found so far. Type expansion in this representation
has exactly two mechanisms: a tuple expands structurally, and generic instantiation
substitutes. Struct and enum types are **nominal**, so a type never grows by traversing a
definition, however large the definition is. The only ways to turn one written occurrence
into two type occurrences are therefore a name, which lets one type be used twice from a
line of constant length, and a call, which can mention a type parameter twice in a return
type. The charge points are the mechanisms, which is why they are exhaustive rather than
merely sufficient so far.

Because the refusal is a mark ([ADR-0029](0029-marked-core.md)), the rest of the function
still checks and the file still answers queries. It is reported **once per body**: past the
ceiling every later type is built on a mark and grows again, so reporting each crossing
turns one mistake into a column of them. This follows the parser, which reports
`nesting-limit` once per file for the same reason.

512 is far above anything real. Nothing in the acceptance corpus or the self-hosting
rehearsal, the largest Wizzy program that exists, comes near it; a struct or an enum counts
as one node however many fields it has, so only tuples, containers, function types and
generic arguments contribute. A type written wide enough to exceed it is refused like an
inferred one, and the repair is the same: name the shape.

The diagnostic names the shape rather than the number, and the explanation points at the
repair that always works: give the shape a `struct` or an `enum` name, which collapses it
to one node.

## Rationale

The alternative is to remove the class rather than cap it, by making `Ty` a DAG: intern
subterms behind an index or an `Rc`, keep union-find bindings, and expand only for display.
That is the better end state. It also fixes the cost this decision leaves behind, and it is
not a pre-freeze change: it touches every representation-aware path in the checker, and the
freeze is about the surface, not the checker's internals.

The cap is what holds when the next blowup shape is found, which is why it lands regardless.

**What this does not fix, stated plainly.** The cap converts an unbounded exponential into a
bounded linear cost, not into a cheap one. A shape whose types grow one layer per line
(`let v = [u]`, repeated) keeps types linear and total work quadratic, and the cap only
bounds the constant: a 458 KB file of that shape went from over 60 seconds to 5.7 seconds,
and a 108 KB one from 14.4 seconds to 1.1. That is linear in file size with a large
constant, which is ordinary compiler behaviour rather than a denial of service, and it is
the interning change that makes it cheap. Until then the residual is recorded here rather
than left for someone to rediscover.

> **Phase, recorded 2026-09-06.** The interning change is funded under G-028's finer
> checker invalidation in the [program map](../../ROADMAP.md#program-map) and lands when
> the 1M-line edit tier needs it. It changes no observable behaviour, so it needs no record
> of its own.

The number is a judgement, not a derivation, and the two directions cost differently.
Raising it costs time on pathological input in proportion; lowering it risks refusing a
legitimate program, which is much worse. 512 was chosen as the smallest value that clears
both the written-depth bound and every real program available to measure.

## Revisit if

- Any program a person actually wrote reports `type-size-limit`. The ceiling is wrong, not
  the program; raise it and record what needed the room.
- `Ty` gains structural sharing. The cap should stay, because it is the general guard, but
  the number can rise a long way once size stops implying work.
- **Struct or enum types stop being nominal**, or a construct is added that mentions a type
  parameter twice outside a return type. The exhaustiveness argument rests on nominality:
  it is what stops a type expanding through a definition. Either change breaks the argument
  itself rather than the constant, and the ceiling would need a third charge point or a
  different shape entirely. This is the design trigger, and it fires before any measurement
  does.
- A blowup is found that passes through neither a binding nor a call result. That would
  mean the argument above is wrong, not merely incomplete. The next candidate is a running
  per-body budget charged as nodes are allocated, which covers every site at the cost of
  touching every allocation.

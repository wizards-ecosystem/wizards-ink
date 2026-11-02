# ADR-0048: Sorting by a Key, and `Desc`

- Status: accepted (amended by [ADR-0077](0077-ordering-keys-are-evaluated-before-mutation.md))
- Date: 2026-08-25
- Amends: [ADR-0024](0024-derived-traits.md)

## Problem

`sort` takes a list and nothing else. `ps.sort(fn(x, y) { ... })` is `error[arity]`, and
there is no way to sort by a key.

[The generated corpus](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/generated/runs/2026-08-24-opus-5.md) found this independently
in both generators, and generator A called it *"the one task where the program I shipped is
meaningfully worse than the program I wanted, and I never found an intended way"*. It is
the first candidate [ADR-0016](0016-corpus-split-and-gates.md)'s evidence mechanism has
produced under its own stated condition: a program that should work and does not.

The workaround is decorate–sort–undecorate, which nothing in the spec points at:

```wzi
var keyed: List<(Int, String, Player)> = []
for p in players {
    keyed.push((-p.score, p.name, p))
}
keyed.sort()
```

Nine lines, a negated key that works only because the key is numeric, and a copy of every
element. **Descending on a `String` key is not expressible at all**, because the trick is a
negated key and strings do not negate.

A compiler also sorts constantly — diagnostics by span, candidates by rank, effects into
the canonical order `wzi fmt` and `wzi effects` share.

## Decision

**`sort_by_key(f)` sorts a list by the key `f` returns, and `Desc(k)` is a key that orders
in reverse.**

```wzi
players.sort_by_key(fn(p) { p.score })
players.sort_by_key(fn(p) { Desc(p.name) })
players.sort_by_key(fn(p) { (Desc(p.score), p.name) })
```

- `sort_by_key` is `inout` and sorts in place, like `sort`.
- Each key is computed **once per element**, not once per comparison.
- Multi-key and mixed-direction sorting come from tuples, which already derive `Ord`
  lexicographically.
- **`sort` and `sort_by_key` are stable.** This was already true of the implementation and
  specified nowhere; it is now a guarantee, because stability is what makes key sorting
  composable.
- `Desc` is a **compiler-known** std type. Its `Ord` is the inverse of the structural
  derivation, which [ADR-0024](0024-derived-traits.md) forbids writing by hand, so `Desc`
  cannot be defined in Wizzy. It joins `Option`, `Result`, `List`, `Map`, `String` and
  `Range` as a type with compiler support.
- `min_by_key` and `max_by_key` take the same shape when they land.

**No `sort_by(cmp)`.** Hand-written comparators are not admitted.

## Rationale

The deciding case is descending on a string, because it is what rules the smallest option in
or out. `sort_by_key` alone cannot express it. A direction argument —
`sort_by_key(f, Desc)` — cannot express descending-then-ascending, which is the actual
failing task. `Desc` as a key wrapper is the only shape where the hard case has the same
form as the easy one.

`sort_by(cmp)` was refused. It is the most powerful option and it re-opens the door
[ADR-0024](0024-derived-traits.md) closed on purpose: an inconsistent comparator is a bug
class the structural derivation exists to make unwritable, and it would require exposing an
`Ordering` type and a `compare` on every type. `sort_by_key` never lets a user describe an
order — only which value to order *by*, with the derivation doing the ordering.

Reversing after sorting was considered and is worse than it looks. `sort_by_key(name)` then
`reverse()` is not `Desc(name)`: reversing also reverses the tie order, silently destroying
stability. Providing it as an escape hatch would invite exactly that bug.

`Desc` being compiler-known is a real cost and is recorded rather than glossed. It is not a
new category — six prelude types already have compiler support — but it does mean `Desc`
cannot be read as ordinary library code, and a user cannot write a second one.

Computing keys once per element is an evaluation and cost contract, not an asymptotic
improvement over decorate-sort-undecorate. ADR-0077 records the front-to-back order,
failure boundary, effect behavior, and ordinary prelude implementation.

## Revisit if

A sort is needed whose order cannot be expressed as a key at all — a genuine comparator, not
a key with a wrapper. Natural-language collation is the likely candidate. The answer would
be a locale-aware key type rather than `sort_by`, and if that is not possible, the
superseding ADR has to explain why `Ord` should become user-writable.

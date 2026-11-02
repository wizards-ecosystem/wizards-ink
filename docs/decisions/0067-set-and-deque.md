# ADR-0067: `Set` and `Deque` Enter the Prelude

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0028](0028-stdlib-scope.md),
  [ADR-0061](0061-loops-and-matching-stand.md) (iterable inventory)

> **Evidence correction (2026-08-26).** A List with a monotonically increasing head gives
> linear-time BFS, Map plus loops can express set operations, and users can implement a
> binary heap over List with logarithmic push/pop. The costs are retained queue storage,
> indirect set semantics, and user-maintained machinery—not inability to express the
> bounds. Set and Deque remain accepted; whether Heap belongs in the prelude remains an
> evidence question. See the [foundation audit](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/audit-2026-08-26-foundations.md#complexity-evidence-corrections).

## Problem

The prelude has `List` and `Map`. Solving standard algorithm problems in Wizzy exposed what
that omits, and two of the omissions are not conveniences.

**No set.** Membership testing, deduplication and the visited-set in every graph traversal
are written `Map<T, Bool>` today. Map plus loops can compute union, intersection and
difference, but the type does not enforce the set invariant or name those algebraic
operations.

**No double-ended queue.** Every breadth-first search wants O(1) removal from the front.
`List` gives O(n), so the idiom becomes a list plus a manually maintained head index, which
is correct, unreadable, and never reclaims the consumed prefix.

A third omission — a standard **heap** — makes users maintain the indexing and repair
loops behind Dijkstra, streaming top-k, merge-k-sorted and running median. A binary heap
over `List` can still meet the required bounds. It is left out of this record on purpose;
see below.

## Decision

**`Set<T>` and `Deque<T>` join the prelude.**

```wzi
var seen = Set<Int>()
seen.add(3)
if seen.contains(3) { ... }
let shared = left.intersect(right)

var queue = Deque<Node>()
queue.push_back(start)
let next = queue.pop_front() ?? break
```

Both are ordinary types: constructed with call syntax
([ADR-0017](0017-call-syntax-constructors.md)), used through UFCS
([ADR-0020](0020-simplicity-triple.md)), iterated by `for`, and carrying no new syntax.
`Set<T>` requires `T` to derive `Eq` and `Hash`; iteration order is insertion order, as
`Map`'s already is.

**Everything else stays evidence-gated** under [ADR-0016](0016-corpus-split-and-gates.md) —
`Heap`, a frequency-counting function, a filled-list constructor, a defaulted map subscript,
and any sorted map or set. Each is a plausible addition and none has a failing program
recorded against it yet.

[ADR-0068](0068-leetcode-evidence.md) is the mechanism that will produce those programs, and
`Heap` is expected to be the first thing it names.

## Rationale

`Set` and `Deque` are taken ahead of evidence because each has **laws the existing types do
not have**, which is a different argument from convenience. A set is not a map with dummy
values: a `Map<T, Bool>` admits false entries and exposes map operations instead of set
algebra. A deque is not a list: its contract is amortized O(1) at both ends while reclaiming
consumed storage, which no head-index `List` queue provides as one abstraction.

That distinction is what separates these two from the deferred list.
`words.counted()`, `List.filled(n, v)` and `graph[u, default: []]` are all expressible today
with a loop; they would be shorter, not more capable. Under
[ADR-0041](0041-evidence-source.md)'s two modes, they are additions, and additions wait for
a program.

`Heap` is the uncomfortable case and is deferred deliberately rather than by oversight.
Users can implement its bound over `List`, but the repair loops are easy to get wrong and a
trusted implementation may earn its standard-library weight. What it lacks is recorded
frequency and usability evidence, and the project has just adopted a mechanism that
produces both cheaply. Landing it on argument alone, days before the evidence channel opens,
would set the precedent that the gate yields to a persuasive case, which is the failure mode
[ADR-0016](0016-corpus-split-and-gates.md) exists to prevent.

Sorted maps and sets are deferred on volume as well as process: they are the heaviest
structures to specify, and `Heap` covers most of what people reach for them for.

## Revisit if

For the deferred set: a program that should work and does not, recorded in
`generated/` under [ADR-0068](0068-leetcode-evidence.md) or
[ADR-0041](0041-evidence-source.md). For `Set` and `Deque` themselves: if either turns out
to want an interface the prelude cannot express — a set that is not hash-based, a deque
with a fixed capacity — that is a superseding ADR about the standard library's rings, not
about these types.

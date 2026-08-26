# ADR-0067: `Set` and `Deque` Enter the Prelude

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0028](0028-stdlib-scope.md)

## Problem

The prelude has `List` and `Map`. Solving standard algorithm problems in Wizzy exposed what
that omits, and two of the omissions are not conveniences.

**No set.** Membership testing, deduplication and the visited-set in every graph traversal
are written `Map<T, Bool>` today. That works and reads badly, and it cannot express the set
operations — union, intersection, difference — at all.

**No double-ended queue.** Every breadth-first search wants O(1) removal from the front.
`List` gives O(n), so the idiom becomes a list plus a manually maintained head index, which
is correct, unreadable, and never reclaims the consumed prefix.

A third omission — a **heap** — blocks a genuinely large class: Dijkstra, streaming top-k,
merge-k-sorted, running median. It is left out of this record on purpose; see below.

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
values: it has operations with algebraic meaning, and modelling it as `Map<T, Bool>` makes
`union` unwritable rather than merely awkward. A deque is not a list: its contract is O(1)
at both ends, which is a complexity guarantee no `List` idiom provides.

That distinction is what separates these two from the deferred list.
`words.counted()`, `List.filled(n, v)` and `graph[u, default: []]` are all expressible today
with a loop; they would be shorter, not more capable. Under
[ADR-0041](0041-evidence-source.md)'s two modes, they are additions, and additions wait for
a program.

`Heap` is the uncomfortable case and is deferred deliberately rather than by oversight. It
is not a convenience — its absence changes achievable complexity — so it would qualify on
the same grounds as `Deque`. What it lacks is a recorded program, and the project has just
adopted a mechanism that produces one cheaply. Landing it on argument alone, days before the
evidence channel opens, would set the precedent that the gate yields to a persuasive case,
which is the failure mode [ADR-0016](0016-corpus-split-and-gates.md) exists to prevent.

Sorted maps and sets are deferred on volume as well as process: they are the heaviest
structures to specify, and `Heap` covers most of what people reach for them for.

## Revisit if

For the deferred set: a program that should work and does not, recorded in
`generated/` under [ADR-0068](0068-leetcode-evidence.md) or
[ADR-0041](0041-evidence-source.md). For `Set` and `Deque` themselves: if either turns out
to want an interface the prelude cannot express — a set that is not hash-based, a deque
with a fixed capacity — that is a superseding ADR about the standard library's rings, not
about these types.

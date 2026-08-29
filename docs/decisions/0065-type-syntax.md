# ADR-0065: Optional Is `T?`; Collections Keep Their Names

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0012](0012-generics-in-v01.md)
- Amended by: [ADR-0079](0079-one-explicit-type-application.md), which makes the
  collection construction spelling an instance of general call-site type application

## Problem

A first reader of Wizzy code, reviewing solutions to standard programming problems, stopped
at the type-level syntax more than at anything else:

```wzi
fn two_sum(numbers: List<Int>, target: Int) -> Option<(Int, Int)> {
    var seen: Map<Int, Int> = [:]
```

Three separate complaints, all fair.

**`Option<(Int, Int)>` is heavy** for the shape that appears on a large fraction of
signatures — "this may not have an answer".

**`[:]` is indefensible.** It means "empty map", it can only be learned by being told, and
it forces the line to state the type separately because the literal cannot say what it
holds. The same applies to `[]` in `var xs: List<String> = []`.

**`<>` reads as noise** in nested positions — `Map<String, List<String>>`.

## Decision

**1. `T?` is the type-level spelling of `Option<T>`.** They are the same type; `?` is
notation, not a new concept.

```wzi
fn two_sum(numbers: List<Int>, target: Int) -> (Int, Int)?
fn binary_search(sorted: List<Int>, target: Int) -> Int?

struct TreeNode {
    value: Int
    left: TreeNode?
    right: TreeNode?
}
```

`Some` and `None` are unchanged — `?` spells the type, not the values, so patterns and
construction read exactly as before. `Option<T>` remains legal and is what `wzi fmt`
rewrites *from*: the canonical written form is `T?`.

**2. Collection types keep their names.** `List<T>` and `Map<K, V>`, not `[T]` and
`[K: V]`. Angle brackets stay.

**3. An empty collection is built with a constructor, not a literal.** `[:]` is removed.
The original collection-only exception is superseded by ADR-0079; these are ordinary
explicitly applied generic calls.

```wzi
var seen = Map<Int, Int>()
var expected = List<String>()
```

Non-empty literals are unchanged — `[1, 2, 3]` — and `[]` remains legal where the type is
already known from context, such as `return []` in a function returning a list.

## Rationale

The three complaints do not have one answer, which is why they get three.

`Option` earns sugar and the collections do not, because of how often each appears and how
much each costs. An optional is on the return type of most partial functions; a nested
generic is not. And `?` is understood on sight by anyone who has met Swift, Kotlin, C#,
TypeScript or Dart, whereas `[K: V]` is Swift-specific notation that makes `[` mean three
different things — literal, index, and map type.

Spelling collections as words was chosen over Swift-style brackets on the readability
criterion directly: `Map<String, List<String>>` says what it is in English, and
`[String: [String]]` requires decoding. The angle brackets are the cost of that, and they
are one rule rather than three.

`List[Int]` with square brackets was weighed. It removes the `>>` nested-generic parse
problem that angle brackets cause, which is a genuine benefit — but it makes `[` overloaded
in the same way the Swift form does, and the parse problem is the compiler's to solve
rather than the reader's.

Removing `[:]` follows from [ADR-0017](0017-call-syntax-constructors.md) rather than being
a new idea: Wizzy builds values with call syntax, so `Map<Int, Int>()` is the form the
language already has. It also removes the double statement — the old line named the type in
the annotation *and* implied it in the literal, and the new line names it once.

## Revisit if

`T?` is found to read badly in a position where it nests — `List<Int?>?` or similar. Swift
and Kotlin both live with this, but if it appears often in real Wizzy the answer is a style
rule about when to write `Option<T>` explicitly, not removing the sugar.

# Wizzy v0.1 Spec, 4. Expressions and Control Flow

This chapter defines blocks, `if`, `match`, loops, typed holes, ranges, tuples, and operator
precedence.

Decisions: [ADR-0117](../decisions/0117-one-spelling-per-loop-intent.md),
[ADR-0061](../decisions/0061-loops-and-matching-stand.md),
[ADR-0181](../decisions/0181-for-inout-leaves-the-language.md), and
[ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md).

Wizzy is expression-oriented: `if`, `match`, and blocks are expressions. Loops are
statements.

## Blocks

A block `{ ... }` evaluates its statements in order; its value is the value of its final
expression, or the unit value `()` if it ends with a statement. A block with a statement
that never completes, one of type `Never` such as `return x` or a `loop` with no `break`
of its own, has type `Never` when it ends with a statement, since its end is never reached
([ADR-0045](../decisions/0045-never-expressions.md)).

```wzi
let y = {
    let base = expensive()
    base * 2           // block's value
}
```

## Function bodies and `return`

A function body is a block; its final expression is the return value. `return expr`
(or bare `return` for unit) exits early.

```wzi
fn classify(n: Int) -> String {
    if n == 0 {
        return "zero"
    }
    if n > 0 { "positive" } else { "negative" }
}
```

## `if` / `else`

```wzi
if score > 90 {
    print("great")
} else if score > 50 {
    print("ok")
} else {
    print("try again")
}
```

As an expression, both branches are required and must have the same type:

```wzi
let label = if x >= 0 { "pos" } else { "neg" }
```

Braces are always required; the condition takes no parentheses; the condition must be
`Bool`, or `let PAT = EXPR` to branch on a pattern
([chapter 6](06-pattern-matching.md#if-let-and-while-let)).

## `match`

`match` is an expression; see [chapter 6](06-pattern-matching.md) for patterns and
exhaustiveness.

```wzi
let area = match shape {
    Circle(r) => 3.14159265 * r * r
    Rect(w, h) => w * h
    Empty => 0.0
}
```

## Loops: one spelling per intent

Wizzy has three loop forms and one canonical spelling for each intent. They lower to one
shared loop mechanism ([ADR-0117](../decisions/0117-one-spelling-per-loop-intent.md)):

```wzi
// 1. Iteration, by far the most common form
for user in users {
    print(user.name)
}

for i in 0..10 {       // range: 0,1,...,9 (end-exclusive). `..=` is end-inclusive.
    print("{i}")
}

// 2. Condition loop, checked before each pass
var count = 0
while count < limit {
    count += 1
}

// 3. Infinite loop, exited from the middle with break
loop {
    let msg = inbox.receive()
    if msg.is_done() { break }
    handle(msg)
}
```

`for` must have a pattern, `in`, an iterable expression, and a block. `while` must have
one `Bool` condition and a block; it checks the condition before the first pass and again
after every continuing pass. `while let PAT = EXPR` is the same pre-test loop with a
refutable pattern in place of the `Bool`: it repeats while the pattern matches
([chapter 6](06-pattern-matching.md#if-let-and-while-let)). `loop` must be followed
immediately by its block. There is no truthiness or `do while`. An internal `break` covers
a post-test exit.

Condition-form and bare `for` are outside the grammar. They are not aliases,
compatibility forms, or special migration cases in the parser.

`for x in e` iterates a `List<T>`, `Set<T>`, or `Deque<T>` (binding each element by
value), `Bytes` (binding each `Byte` in order), a range or a reversed range ([Ranges](#ranges)), or a `Map<K, V>` (binding
`(key, value)` in insertion order; see tuple note below), or an `Arena<T>` (binding
`(handle, value)` for each live slot in ascending slot order, and consuming a linear arena). Set iteration is insertion order; deque iteration is front to back. Loops
are statements and evaluate to `()`.

The binder is a **pattern**, not a name, and it destructures whatever it is given,
not only the pair a `Map` yields:

```wzi
for (n, name) in [(1, "one"), (2, "two")] {
    print("{n} is {name}")
}
```

An irrefutable pattern only: the binder runs on every element, so there is nowhere for
a non-match to go. `for (a, b) in pairs` and `for x in xs` are the same rule.

### Updating elements in place

`for` gives its binder a value, so assigning to the binder never changes the collection. To change
a mutable `List`'s elements in place, loop over its indices and write each one:

```wzi
fn double_all(xs: inout List<Int>) {
    for i in 0..xs.len() {
        xs[i] *= 2
    }
}
```

The range is computed once, before the first pass. The body may read and write the list, and each
access is bounds-checked where it happens, so a body that shrinks the list panics at the index that
is now out of bounds. A copy of the list made before the loop stays unchanged.

`for inout x in &xs` is refused with `no-for-inout`
([ADR-0181](../decisions/0181-for-inout-leaves-the-language.md)).

## `break` and `continue`

- `break` exits the nearest enclosing loop.
- `continue` skips to the next pass: iteration advances to the next element, `while`
  rechecks its condition, and `loop` starts its next pass.
- `break`, `continue` and `return` are **expressions of type `Never`**
  ([ADR-0045](../decisions/0045-never-expressions.md)). They produce no value, so they
  unify with whatever type the position wants, which is why a match arm needs no block
  around one, and why a guard can sit in a binding:

  ```wzi
  let cfg = maybe_config ?? return Err(NoConfig)
  let step = if x > 0 { x } else { continue }

  match found {
      Some(n) => return Ok(n)
      None => Err("nothing")
  }
  ```

  A `Never` expression in statement position is not a discarded value, so
  `unused-result` does not apply to one.
- A `loop` whose body holds no `break` of its own never completes, so it has type `Never`
  and a body that ends with it needs no value after it. A `break` inside a nested `for`,
  `while` or `loop` belongs to that loop. `for`, `while` and `while let` always have type `()`,
  because each can finish:

  ```wzi
  fn first_negative(xs: List<Int>) -> Int {
      var at = 0
      loop {
          if xs[at] < 0 {
              return at
          }
          at += 1
      }
  }
  ```
- They carry no value of their own and take **no labels**. A label, `'outer: loop` or
  `outer: for` before a loop and `break 'outer` or `continue outer` after a jump, is
  `no-loop-labels`; a value after `break` or `continue`, or a loop where an expression
  goes (`let x = loop { }`), is `no-loop-values`. Exiting an *outer* loop from a
  nested one means extracting a function and using `return`, which is nearly always the
  more readable program anyway:

```wzi
fn find_marked(grid: Grid) -> Cell? {
    for row in grid.rows {
        for cell in row {
            if cell.marked { return Some(cell) }
        }
    }
    None
}
```

## Typed holes

`???` is an expression you have not written yet, and the compiler treats it as the type
that belongs there rather than as a mistake:

```wzi
fn lookup(id: Int, fallback: User) -> User {
    ???
}
```

```text
warning[hole]: `???` here is User
```

A hole is a **warning**, not an error. A hole alone never makes a program fail to check,
and it adds no error about the code around it, because a hole takes the type its use
requires instead of producing one. That is the expected type where there is one, and
otherwise what the use itself says: `match ??? { Some(v) => v + 1, None => 0 }` makes it
`Option<Int>`, `???(1)` in a function returning `Int` makes it `fn(Int) -> Int`, and
`-???` returned from that function makes it `Int`. The code around a hole keeps its own
rules, so an error it would have with any value in the hole's place stays:
`let s: String = -???` is an error, because nothing negates to a `String`, and a use that
needed a type before any line gave it one is reported as it would be without the hole. A
hole nothing pins down is reported as such, with no type. The value of such a hole never
arrives, so what is computed from it alone fits any use: a loop over `???` runs no pass,
`???.len()` never returns, and a call that cannot choose among several functions until it
knows that value is never reached. The linear checker treats a hole as the value it stands
for, not as an exit, so a resource closed twice after a hole is still reported.
`wzi check --deny-warnings` is how CI says that a `???` left in the code is not done. A
`uses` clause on a function that still has a hole is not checked in either direction: a
clause is a proof about a body, and this body is not written yet.

Running a program until it *reaches* a hole is a panic that says what belonged there:

```text
panic: reached a hole: `???` here has to be User
```

Ask what would fill it with the `fits` query ([design/compiler-architecture.md](../design/compiler-architecture.md)):
what already has the type comes first, then what would have it after a call, smallest and
quietest first, and a candidate whose effects the enclosing clause does not allow is not
a fit at all, however well it types.

## Ranges

`a..b` (exclusive) and `a..=b` (inclusive) produce an ordinary `Range` value over `Int`
([ADR-0051](../decisions/0051-ranges-are-values.md)). A range can be bound, passed,
returned, stored, compared, interpolated, matched structurally, used as a map key, and
iterated. `Range` has one representation for both spellings and carries the start, end,
and whether the end is included.

```wzi no-parse
fn window(first: Int, last: Int) -> Range { first..=last }

let selected = window(2, 5)
for i in selected { ... }
```

Lists accept the value directly as a slice bound: `xs[selected]`; bracket syntax also
serves list assignment and inout paths. Strings take the same value through the unit-explicit `slice(selected)` and
`byte_slice(selected)` functions ([chapter 8](08-strings.md)).

Iteration stays lazy. A literal loop such as `for i in 0..1_000_000` does not allocate a
Range value merely to take it apart again. `to_list()` materializes one:
`(1..=3).to_list()` is `[1, 2, 3]`, and an empty range gives `[]`. `map(f)` calls `f` on
each value in order and collects the results: `(1..4).map(fn(i) { i * i })` is `[1, 4, 9]`,
an empty range gives `[]`, and a callback that panics stops the walk with its panic
([ADR-0178](../decisions/0178-standard-library-gaps-are-decided-per-gap.md)).

In pattern position, `1..=5` is always an integer range pattern in the scrutinee's integer
type, never a literal Range to compare. Match a Range value with a binding or structural
pattern.

A range whose start is past its end is **empty**, and iterating it is not an error: `1..0`,
`5..5`, and `1..=0` all run their body zero times, and `5..=5` runs it once. `for i in
0..n` is the shape almost every loop has, and `n == 0` is an ordinary thing for a length to
be; a language that made it a panic would make every such loop wrong. Ranges never count
down: `for` over `b..a` with `b > a` is empty, not reversed.

An inclusive range reaching `Int`'s largest value terminates and does not overflow.

`(a..b).reversed()` and `(a..=b).reversed()` count down instead. They return a `Stride`,
a prelude type that is an opaque plain value: it visits the values the range holds from the
last to the first, `(1..4).reversed()` giving 3, 2, 1 and `(1..=4).reversed()` giving 4, 3,
2, 1. `for` accepts a `Stride` as it accepts a `Range`, and `for i in (a..b).reversed()` does not
allocate a Range or a Stride merely to take it apart again. An empty range reversed runs zero
times. A reversed inclusive range that starts at `Int`'s smallest value or
ends at its largest terminates. A `Stride` is not a window: `xs[(0..2).reversed()]` is a
type error, because a slice takes the ascending `Range` and nothing else. It has no
constructor, fields or pattern outside the prelude, and no `step_by` exists. `for` still
iterates only the closed set above; it does not consume an iterator
([ADR-0178](../decisions/0178-standard-library-gaps-are-decided-per-gap.md)).

**Slicing is the exception, deliberately.** `xs[2..2]` is `[]`, but `xs[3..1]` panics. In a
loop the bounds are usually a count that came out zero; in a slice they are two positions
in one sequence the author picked, and a start past its end is not a small answer but a wrong
one.

## Tuples

Fixed-size anonymous products: `(1, "a")`, type `(Int, String)`, accessed by
destructuring only (`let (n, s) = pair`); there is no `.0`/`.1` field syntax in v0.1. Tuples exist
mainly to serve multiple returns and map iteration.

A tuple has two or more elements. In an expression, parentheses group, so `(x)` is `x`, and
`(x,)` is `one-tuple`. A type or a pattern has no grouping parentheses: `(T)`, `(T,)`, `(x)`,
and `(x,)` there are `one-tuple`.

Destructuring also works on **assignment** to existing `var`s
([ADR-0022](../decisions/0022-shortcuts.md)): the right side is evaluated fully first,
then targets are assigned left-to-right. A single target evaluates the other way round: its
base and index first, then the right side, then the write, on the tree walker and the VM alike.

```wzi
(a, b) = (b, a)          // swap without a temp
(lo, hi) = bounds(xs)    // multi-return into existing vars
```

## Operator precedence (high → low)

```
.  ?.  ()  []             access, optional chaining, call, index
!  -  ~  try              unary
*  /  %
+  -
<<  >>                    shifts
&                         bitwise and
^                         bitwise xor
|                         bitwise or
== != < <= > >=
&&
||
??  ..  ..=               or-else and ranges (lowest; parenthesize inside arithmetic:
                          (counts[w] ?? 0) + 1)
```

`??`, `..` and `..=` share the lowest level, and a range's right bound parses as a whole
expression: `1 + 1..3 + 1` is `2..4`, `a ?? 1..3` is `(a ?? 1)..3`, and `1..3 == 1..3` is a type
error, because it parses as `1..((3 == 1)..3)`.

Ordering comparisons chain in one direction
([ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)):
`a < b <= c` means `a < b && b <= c` with `b` evaluated once, and `a > b >= c` is the
descending form. Operands are evaluated left to right, each at most once, and the chain
stops at the first comparison that is false, so `c` is not evaluated when `a < b` fails.
Every operand has one type, the first operand's (a literal first operand takes the
second operand's type, as in `0 < x <= limit`), and that type must be ordered. A chain
mixing `<`/`<=` with `>`/`>=`, or including `==` or `!=`, is the compile error
`comparison-chain`; write those comparisons joined by `&&`. A parenthesized comparison is
an operand, not a link, so `(a < b) < c` compares a `Bool`.

```wzi
fn inside<T: Ord>(low: T, x: T, high: T) -> Bool {
    low <= x <= high
}
```

The bit operators bind tighter than comparison, so `flags & mask != 0` is
`(flags & mask) != 0`, and looser than arithmetic, so `1 << n - 1` is `1 << (n - 1)`
([ADR-0157](../decisions/0157-numeric-domains-preserve-their-values.md)). They work on
integer types only ([chapter 3](03-types.md#integer-arithmetic-and-bits)).

**Operators never run user-written code**
([ADR-0021](../decisions/0021-calls-and-constants.md)): arithmetic operators are
built-in and purely numeric; comparison operators are structural, supplied by the
compiler's derived `Eq`/`Ord` ([chapter 10](10-traits.md)), so `p1 == p2` and
`points.sort()` work for your structs, but there is no operator overloading: a function
declared with an operator for its name, `fn +(a: V, b: V)` or `fn operator==(...)`, is
`no-operator-overloading`, and its body is still checked. Math-flavored APIs read via UFCS:
`v1.plus(v2)`, `p.offset(d).scaled(2.0)`.

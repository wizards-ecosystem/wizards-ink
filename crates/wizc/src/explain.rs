//! Long-form explanations, one per diagnostic code: why the language is like that.

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{push_admitting_shell, text_eq};
use crate::compiler_control::{CompilerError, CompilerRequest};

const EXPLANATIONS: &[(&str, &str)] = &[
    (
        "unparsed-hole",
        "\
A `{` opened an interpolation hole whose contents are not an expression.

Every double-quoted string interpolates, so `{` always starts a hole and the
lexer reads what follows as code. When that text is not an expression the most
likely reading is that both braces are text, which is written `{{` and `}}`.
Source embedded in a string doubles every brace it contains; a `raw\"...\"`
string turns holes off entirely and is usually what a program about programs
wants.

The other reading is a hole that was meant and typed wrong, in which case the
expression inside it is what needs fixing.

See docs/spec/08-strings.md.",
    ),
    (
        "missing-effect",
        "\
A function does something its `uses` clause does not mention.

A `uses` clause is a proof, not a comment: the compiler infers what a body
really does across the whole call graph and holds the clause to exactly that.
Reaching one `io` primitive, however deep, puts `io` in the clause.

    fn greet(name: String) {        // error: this uses io
        print(\"hello, {name}\")
    }

    fn greet(name: String) uses io {
        print(\"hello, {name}\")
    }

You do not have to write these by hand. `wzi fix` inserts and updates every
clause in a file, and the same code renders them, so a machine-written clause
and a hand-written one are byte-identical.

See docs/spec/05-functions.md and docs/design/effects.md.",
    ),
    (
        "ambient-across-boundary",
        "A `pub` function of a package other programs import reaches ambient authority:
it calls a convenience form such as `fs.exists(path)`, which acts on the host
directly, and its `uses` clause does not say `ambient`. Whoever imports the
package can read the clause, so it must tell them.

    pub fn present() -> Bool uses fs.read {       // error: reaches ambient authority
        fs.exists(\"config.txt\")
    }

There are two ways out. Take the capability, so the caller decides what the
function may touch:

    pub fn present(dir: fs.Dir) -> Bool uses fs.read {
        match dir.exists(\"config.txt\") {
            Ok(found) => found
            Err(_) => false
        }
    }

Or declare `ambient`, and accept what that says in the manifest:

    pub fn present() -> Bool uses ambient, fs.read {
        fs.exists(\"config.txt\")
    }

`wzi fix` applies the second. `ambient` is nominal: a program that calls such
a function gains `ambient` itself, restricted mode then needs `--allow
ambient`, and `--deny-all` refuses it. The root package and private functions
are exempt, and a `pub` function that reaches ambient authority through a
private callee is covered.

See docs/spec/13-effects.md and
docs/decisions/0194-ambient-is-checked-where-a-package-boundary-is.md.",
    ),
    (
        "arity",
        "\
A call has more arguments than the function has parameters, or fewer.

The count in the message includes the receiver: `xs.sort(f)` supplies two arguments,
because `a.f(b)` *is* `f(a, b)`: there is no separate method concept
(docs/spec/05-functions.md).

That is also the usual cause of this error. Wizzy's `sort` takes a list and nothing else:

    xs.sort(fn(a, b) { a.score > b.score })    // arity: takes 1, given 2

There is no comparator parameter and no `sort_by`. Select a lawful derived key with
`sort_by_key`; wrap any descending component in `Desc`:

    players.sort_by_key(fn(p) { (Desc(p.score), p.name) })

The callback runs once per element, front-to-back, before the list is rearranged. Tuples
compare left to right, so this sorts by descending score and then ascending name without
admitting a hand-written comparator.

A missing argument is reported as `missing-arg` instead, naming the parameter.

See docs/spec/05-functions.md.",
    ),
    (
        "exclusivity",
        "\
Something reaches storage while a call holds it exclusively.

A call evaluates its callee and every ordinary argument first, left to right. Only then
does `f(&x)` *move* `x` out of its place, for the duration of the call, and write the
result back when it returns (docs/decisions/0003-value-semantics-inout.md).
An argument therefore may read the place the call is about to take:

    xs.push(xs.len())            // fine: `xs.len()` is evaluated first

Two `inout` arguments are both held at once, so they must not overlap. Disjoint fields
are different storage; two indices into one list might be the same element:

    both(&p.a, &p.b)             // fine
    both(&xs, &xs)               // exclusivity
    both(&xs[0], &xs[1])         // exclusivity

A closure written in the arguments may run while the call holds its places, so it cannot
touch one of them:

    call_it(&x, fn() { x + 1 })  // exclusivity

Bind what the closure needs before the call and capture that instead.

See docs/spec/05-functions.md.",
    ),
    (
        "no-for-inout",
        "\
`for inout` is not part of Wizzy.

To change the elements of a list in place, loop over its indices and write each element:

    var xs = [1, 2, 3]
    for i in 0..xs.len() {
        xs[i] *= 2
    }

Ordinary `for x in xs` reads each element. A function that changes one element takes it
`inout`, and the call names that element: `grow(&xs[i])`.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "numeric-op",
        "\
Arithmetic was applied to something that is not a number.

`+ - * / %` are built in and purely numeric, on `Int`, `Float`, the fixed-width integer
types and the raw floats `Float32` and `Float64`
(docs/decisions/0021-calls-and-constants.md). The bit operators
`& | ^ ~ << >>` work on integer types only, and `-` negates only a signed integer or a
float. No user-written function ever hides behind an operator symbol, and no two numeric
types mix implicitly: write `Float(n)` or `Uint32(b)` to convert.

There is no string `+`. Build strings by interpolation:

    \"{first} {second}\"

A common surprise is arithmetic on a `Result`. `try` takes **one** operand expression and
that whole expression has to be the `Result`, so it does not distribute over two fallible
calls:

    Ok(try l.eval() + r.eval())    // numeric-op: r.eval() is still a Result

    let a = try l.eval()
    Ok(a + try r.eval())           // one `try` per fallible call

See docs/spec/04-expressions-and-control-flow.md and docs/spec/07-errors.md.",
    ),
    (
        "unperformable-effect",
        "\
A clause names an effect nothing can perform yet.

An effect reaches a function through a **primitive** (`print` carries `io`,
`fs.read_text` carries `fs.read`) and every primitive today is a compiler builtin.
Declaring an effect gives the name a home; it does not conjure something that performs it.

    effect ai

    fn ask(q: String) -> String uses ai {    // unperformable-effect
        \"...\"
    }

This is deliberately *not* `dead-effect`. That one means the body does not happen to
reach the effect, and its fix (drop the clause) is right. Here no body can reach it, so
dropping the clause would undo what the author meant, and `wzi fix` leaves it alone for
exactly that reason.

Two things make it go away, and neither is a new rule. A `pub` function may reserve the
effect already, because a public clause is a promise about the future
(docs/decisions/0034-effect-versioning.md), so this is silent on a
`pub` signature. And a `binding` or `component` declaration whose `uses` row names
the effect performs it for every function that calls it.

See docs/spec/13-effects.md.",
    ),
    (
        "dead-effect",
        "\
A `uses` clause claims an effect the body cannot reach.

For a non-public function, the clause is checked in both directions. Claiming
less than you do is a lie; claiming more is stale implementation detail that
spreads through every private signature above it.

    fn add(a: Int, b: Int) -> Int uses io {   // error: never uses io
        a + b
    }

Drop the clause. A bare signature is a compiler-verified proof that the current
implementation exercises no authority. Public functions are different: their
canonical clauses are compatibility ceilings and may deliberately reserve room.

See docs/design/effects.md.",
    ),
    (
        "uncanonical-effects",
        "\
The effects are right, but not spelled the way the compiler spells them.

There is one canonical form for any set of effects: sorted, and rolled up so
that `fs.read, fs.write` becomes `fs` when the namespace has nothing else in it.
One set, one spelling, which is what lets `wzi fmt` and `wzi fix` agree without
`wzi fmt` knowing anything about effects, and what stops a merge conflict on a
line no human wrote.

`wzi fix` rewrites the clause.

See docs/design/effects.md.",
    ),
    (
        "escaping-effectful-fn",
        "\
A function value is stored, returned, or passed where its function type does not
allow the authority it may exercise.

A function type carries a row, `fn() uses io`: the most a call of a value of that
type may exercise. A bare `fn` type in *parameter* position is capture-polymorphic:
`map(xs, f)` has whatever effects `f` has, and neither signature says a word about
it. A bare `fn` type anywhere else, in a struct field, a list element or a return
type, has the empty row and means authority-free.

    fn later() -> fn() {
        fn() { print(\"hi\") }      // error: this closure uses io
    }

Write the authority into the type, and the value fits. A smaller row flows where a
larger one is expected, so an authority-free function fits too:

    fn later() -> fn() uses io {
        fn() { print(\"hi\") }
    }

Calling a value of that type then exercises `io` where it is called. A bare
parameter forwards what it is given and cannot be stored as it is; write the row
on the parameter, `f: fn() uses io`, to keep it.

A `fn` nested inside a parameter's type, as in `List<fn() -> Int>`, is a data
position like any other: a collection of handlers that may print is
`List<fn() -> Int uses io>`.

See docs/design/effects.md and docs/spec/05-functions.md.",
    ),
    (
        "unknown-authority",
        "\
A function value flows into a typed position, but what it may exercise is not
known: it comes from a `???` hole, source the parser could not read, or a call
nothing resolves. An unknown summary fits no row, so the value is refused rather
than assumed authority-free. Fill in the hole or fix the call, and the check runs
on what is there.

See docs/spec/13-effects.md.",
    ),
    (
        "row-exceeded",
        "\
A function value's type has a function type inside it, as a parameter or a
result, whose row does not fit the expected type's. Rows are ordered by inclusion,
covariantly in a result and contravariantly in a parameter: a function returning
`fn() uses io` does not fit where a function returning `fn()` is expected, and a
function accepting only `fn()` does not fit where callers pass `fn() uses io`.

See docs/decisions/0037-surface-forks.md, section 4.",
    ),
    (
        "use-after-move",
        "\
A resource was used after it was given away.

A `resource` is a value the world holds exactly once: a file handle, a socket,
a transaction. Passing one to a function that takes it *by value* moves it, and
what is left behind is nothing at all.

    let f = open(path)
    archive(f)              // ownership moves into archive
    close(f)                // error: `f` was already moved

Reading a field (`f.name`), passing it to a `read` parameter (`size(f)`), and
passing it `inout` (`record(&f, x)`) leave it with you, so use it before the
move, or have the callee hand it back.

See docs/spec/12-resources.md.",
    ),
    (
        "resource-not-consumed",
        "\
A linear value is moved on some paths and left live on others.

Cleanup is automatic, but it still needs one ownership state at a control-flow
join. A conditional move would make the value unavailable on one path and live
on another:

    fn main() uses io {
        let l = open(\"audit\")
        if save { archive(l) }
        print(\"done\")
    }                          // error: only one path moved `l`

Move it on every path or after the branches rejoin. A value that remains live at
normal scope end is closed structurally in reverse declaration order.

See docs/spec/12-resources.md and docs/decisions/0082-linearity-is-structural.md.",
    ),
    (
        "linear-constant",
        "\
A module-level binding has a linear value.

Constants and other module-level bindings live for the whole process and can be
read repeatedly, so their type must have `Copy`. A resource, or any tuple,
struct, enum, `List`, `Map`, or `Deque` containing one, is linear and cannot be
stored there.

Create the value inside the function that owns and eventually closes it.

See docs/spec/12-resources.md and docs/decisions/0082-linearity-is-structural.md.",
    ),
    (
        "float-literal-range",
        "\
A float literal names a value `Float` cannot hold.

`Float` is IEEE 754 binary64
(docs/decisions/0013-numeric-semantics.md), so the largest finite
value is about 1.8e308 and `1e400` is not a number it can be. Rounding it to infinity
would make the literal mean something nobody wrote, and reading it as 0.0 is further
still.

    let big = 1e400        // error
    let big = 1e308        // fine

Arithmetic cannot create infinity either: an operation whose binary64 result is
non-finite panics before a Float value exists.

See docs/spec/01-lexical.md.",
    ),
    (
        "nesting-limit",
        "\
An expression, type or pattern nests deeper than Wizzy will follow.

The compiler reads a program into a tree, and every pass after the parser
walks that tree the same way the parser built it. A bound on how deep the
tree may go is what keeps a pathological file a diagnostic rather than a hang,
or, further in, a stack the compiler runs off the end of.

The ceiling is around 256 levels: around, because what encloses a construct
counts toward it too. Nothing written by hand comes near it; a file that hits it
is almost always generated, and the answer is the same either way:

    let deep = [[[[[[ ... ]]]]]]        // no

    let inner = [1, 2, 3]               // yes
    let deep = [[inner]]

Give the inner part a name and use the name. The rest of the file is still
parsed and checked: only the over-deep construct is skipped.",
    ),
    (
        "type-size-limit",
        "\
A name's inferred type has more parts than Wizzy will infer.

A type can grow faster than the source that builds it. Each of these lines
gives a name to a pair of the line before, so the type doubles every line and
a file of twenty-odd lines names a type of a million parts:

    let v0 = 1
    let v1 = (v0, v0)
    let v2 = (v1, v1)                   // and so on

Nothing written by hand reaches the ceiling; the file that does is generated,
or is building a shape that wants a name. Either way the answer is the same:

    struct Pair { left: Int, right: Int }

A call can do the same without a name in sight, because its result may be
larger than what it was handed:

    fn pair<T>(x: T) -> (T, T) { (x, x) }

    let _ = pair(pair(pair(pair(...))))    // doubles every level

A struct or an enum is one part however many fields it has, so naming the
shape is what stops the growth. The refusal is a mark, so the type becomes
unknown and the rest of the function is still checked; it is reported once a
body, because past the ceiling every later type grows from a mark and would
report again.

The parser bounds how deeply a program may be *written*; this bounds how
deeply one may be inferred.",
    ),
    (
        "unconstructible-type",
        "\
A type leads back to itself with no way out, so it holds no values.

    struct Node {
        next: Node
    }

Building a `Node` needs a `Node`. The type has a name and can never have a
value, and every function that claims to return one is a promise nothing can
keep. Every aggregate is behind one pointer already, so the type has a size. Its
recursion never bottoms out.

Put something that can be empty in the way:

    struct Node {
        next: Option<Node>
    }

    struct Tree {
        kids: List<Tree>
    }

An `enum` bottoms out through a variant that does not recurse, which is what
`Nil` and `None` are for:

    enum Chain {
        End
        Link(Int, Chain)
    }

Generic indirection does not help by itself: if `Box<T>` holds a `T`, then
`struct A { b: Box<A> }` still needs an `A` to build an `A`.

An uninhabited type that does *not* recurse (an empty `enum`, or a struct
holding one) is a deliberate choice and is left alone.

See docs/spec/03-types.md.",
    ),
    (
        "resource-without-close",
        "\
A `resource` type has no `close`.

Every resource needs exactly one `fn close(r: T)` in the module that declares
it. That is what a `return`, a failing `try`, a `break` or a `continue`
abandons the value to, and there is no sensible default for something the world
holds once.

    resource Ledger {
        name: String
    }

    fn close(l: Ledger) uses io {
        match l {
            Ledger(name: n) => print(\"closed {n}\")
        }
    }

Taking the value apart with `match` is how the chain of moves ends.

See docs/spec/12-resources.md.",
    ),
    (
        "resource-captured",
        "\
A closure tried to capture a resource.

A closure runs somewhere else, and what it captures it captures as data: a copy
for an escaping closure, a shared cell for a non-escaping one. A resource is the
one thing there is only one of, so neither is possible.

Pass it in as an argument instead, so the move is written down where it happens.

A spawned task is the exception: `spawn f(ledger)` moves `ledger` into the task,
because a task owns what it captures. That works when the value can cross
between tasks (`Transfer`); a resource holding a function or a task or channel
handle stays on its task, and the message names that part.

See docs/spec/12-resources.md, docs/spec/05-functions.md and
docs/spec/11-concurrency.md.",
    ),
    (
        "restart-needs-copy-captures",
        "\
A `supervise restart(limit: n)` body captured a resource.

A restarted body runs again from its start, up to `n` more times, with the values
it captured. A resource moves into the first run and is closed or consumed there,
so a second run would have nothing to start from.

    let ledger = open(\"held\").unwrap()
    supervise restart(limit: 2) { post(ledger) }    // error

Open the resource inside the body, or drop the policy so the body runs once and
takes the resource the way a spawned task does.

See docs/spec/07-errors.md.",
    ),
    (
        "supervise-needs-prelude",
        "\
`supervise` was checked in a program that has no prelude.

A `supervise` policy is the prelude's `Restart`, the value `restart(limit: n)` makes,
and the result is `Result<T, Fault>`. A check that was handed no prelude, which only
a tool that assembles its own module set can do, has no `Restart` to give the policy
and refuses the expression.

    let outcome = supervise restart(limit: 2) { step() }

Load the program through the ordinary loader, which always adds the prelude.

See docs/spec/07-errors.md.",
    ),
    (
        "large-send",
        "\
A channel send may copy a value whose size has no bound.

Sending a value hands the receiver its own copy. When the sent value is the
last use of storage nothing else shares, the send moves it and costs nothing;
when the sender can still read it, the two sides share the storage until one
of them writes, and then the whole collection is copied.

    let rows = load()
    ch.send(rows)        // warning: the sender reads `rows` again below
    print(\"{rows.len()}\")

Send a value built for the message, or send it last. `wzi explain-memory` says
how each send crosses, and runtime observations count every crossing as a
move or a copy.

See docs/spec/11-concurrency.md and docs/design/memory.md.",
    ),
    (
        "spawn-outside-scope",
        "\
`spawn` needs an enclosing `scope`.

`scope { }` is what makes concurrency safe: leaving it (normally, by `return`,
by `break`, or by a panic) first waits for every task it started. No task can
outlive its scope, so no task can leak.

    scope {
        let a = spawn fetch(1)
        let b = spawn fetch(2)
        combine(a.join(), b.join())
    }

The `scope` has to be lexically in the same function or closure body: a closure
does not inherit the scopes around where it was written, because it does not run
there.

See docs/spec/11-concurrency.md.",
    ),
    (
        "capability-crossing",
        "A capability would cross into a spawned task without `delegate`.

A capability is a value, and copying one inside a task is possession. Crossing
into another task is a different act: the sender hands the receiver authority,
so the language makes the handover visible. `delegate(cap)` wraps the
capability in a `Delegated` value that may cross, and `receive` unwraps it.

    fn count(data: Delegated<fs.Dir>) -> Int uses fs.read {
        let dir = receive(data)
        ...
    }

    scope {
        let task = spawn count(delegate(dir))
        task.join()
    }

`spawn count(dir)` is refused, and so is a `Channel<Caps>`: a capability crosses
only inside `Delegated`.

A function value whose type has no `uses` may cross, so a closure takes such a
type only when it holds no capability: storing `fn() -> Int { count(caps) }` in
a field typed `fn() -> Int` is refused too, even when the closure only calls
`delegate(caps)`, because it runs later in another task. Delegate first and
hand over the value (`let handed = delegate(caps)`), pass the capability in as
a parameter, or write `uses` into the type.

See docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md and
docs/decisions/0211-a-function-type-with-no-uses-holds-no-capability.md.",
    ),
    (
        "task-escapes-scope",
        "\
A task handle would outlive the `scope` that started its task.

A task's result belongs to its scope, which closes whatever no `join` took as it
exits. A handle used after that has nothing to join, so it may not be the
scope's value, be stored in a binding declared outside the scope, be returned,
or be captured by a closure that leaves the scope:

    var kept: List<Task<Int>> = []
    scope {
        kept.push(spawn work())     // error: `kept` outlives the scope
    }

Join the task inside the scope and keep its value instead:

    let value = scope {
        let task = spawn work()
        task.join()
    }

A handle a callback stores is not followed; joining it after its scope has
exited panics.

See docs/spec/11-concurrency.md.",
    ),
    (
        "no-string-plus",
        "\
`+` does not join strings.

Wizzy has one way to build text, and it is interpolation:

    let greeting = \"hello, {name}!\"

Any expression with a text form goes in a hole, formatted with `{value:spec}`
when you need it. Keeping `+` numeric means the operator never quietly changes
meaning with the types of its operands, and it means there is one obvious way to
write the common case.

See docs/spec/08-strings.md.",
    ),
    (
        "while-needs-condition",
        "\
`while` checks one condition before every pass: a `Bool`, or a pattern.

Write `while condition { }`, or `while let PAT = EXPR { }` to repeat for as long
as the pattern matches. If repetition has no entry condition, write `loop { }`
instead.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "loop-has-condition",
        "\
`loop` starts its body without an entry condition.

Write `loop { }` when the exit is inside the body, or `while condition { }` when a
condition decides whether each pass starts.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "no-do-while",
        "\
Wizzy has no `do while` form.

Write `loop { }` and put a `break` at the point where the repeated work should stop.
This keeps the exit condition next to the exit it controls.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "no-loop-labels",
        "\
Wizzy has no loop labels.

`break` leaves the nearest enclosing loop and `continue` starts its next pass;
neither names a loop. To leave an outer loop from an inner one, move the loops
into a function and `return` from it, which also names what the search finds:

    fn find_marked(grid: Grid) -> Cell? {
        for row in grid.rows {
            for cell in row {
                if cell.marked { return Some(cell) }
            }
        }
        None
    }

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "no-loop-values",
        "\
A loop is a statement, so it has no value, and `break` and `continue` carry none.

To compute a value with a loop, assign a `var` declared before it, or move the
loop into a function and `return` the value:

    var found = 0
    for x in xs {
        if x % 2 == 0 {
            found = x
            break
        }
    }

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "no-increment",
        "\
There is no `++`.

`n += 1` says the same thing, works on every numeric type, and never has a
before-or-after version to remember. `++` and `--` exist in other languages as
expressions with a value, which is where their sharp edges come from.

See docs/decisions/0022-shortcuts.md.",
    ),
    (
        "no-word-operators",
        "\
The boolean operators are `&&`, `||` and `!`; `and`, `or` and `not` are names.

    if ready && !done { }       // fine
    if ready and not done { }   // error: no-word-operators

`wzi fix` rewrites `and` and `or`, which group exactly as `&&` and `||` do. A
`not` is shown and left to you: `!` binds tighter than a comparison, so
`!a == b` means `(!a) == b`, where Python reads `not a == b` the other way.

An `and ready` or `or ready` continuation gets the same refusal. Calls such
as `and(ready)` still use an ordinary name. The refused operator's operands
are checked too, so fix any name or type errors reported inside them.

See docs/decisions/0054-boolean-operators.md.",
    ),
    (
        "no-bit-assignment",
        "\
Wizzy has no compound bit assignment. `&=` and `|=` are refused spellings.

For a mutable name, write the bit operation and assignment explicitly:

    bits = bits & mask
    bits = bits | flags

The refusal still checks both operands. A complex place may evaluate a call
or index, so there is no automatic rewrite that repeats its evaluation.

See docs/spec/01-lexical.md.",
    ),
    (
        "no-semicolons",
        "\
Statements end at the newline.

There are no semicolons to add, remove, or forget, and no line-continuation
rules to learn: an expression that has not finished simply continues, because
the parser knows it is not finished.

See docs/spec/01-lexical.md.",
    ),
    (
        "closed-punctuation",
        "\
This punctuation is deliberately not part of Wizzy.

The diagnostic at the character gives the language's one spelling for that
job: `//` comments, `{expression}` interpolation, one-character Strings,
ordinary escaped or triple-quoted Strings, and no attributes. A backslash is
an escape only inside a String.

See docs/decisions/0056-reserved-ledger.md.",
    ),
    (
        "int-literal-range",
        "\
An integer literal names a value its integer type cannot hold.

An integer literal is an exact number until its context chooses its type: an
annotation, a parameter or field type, or the other operand of an operator. With no
such context it is `Int`. The value must then fit that type: `Uint8` holds 0 to
255, `Int8` holds -128 to 127, and `Int` holds the 64-bit signed values.

    let mask: Uint8 = 255     // fine
    let mask: Uint8 = 256     // error
    let low: Int8 = -128      // fine: a `-` flush against the digits is part of the literal

No integer type is wider than `Uint128`, whose largest value is
340282366920938463463374607431768211455. A value that already has a type converts
explicitly: `Uint8(n)` panics when `n` does not fit, and `n.checked_uint8()` answers
`None`.

See docs/spec/03-types.md and docs/decisions/0157-numeric-domains-preserve-their-values.md.",
    ),
    (
        "malformed-int-literal",
        "\
A `0x` or `0b` literal contains a digit its base does not have.

`0x` starts a hexadecimal integer, whose digits are `0` to `9` and `a` to `f` in
either case. `0b` starts a binary integer, whose digits are `0` and `1`. An
underscore may separate digits after the prefix. Every letter and digit after the
prefix belongs to the literal, so `0xfg` is one malformed number rather than a
number followed by a name.

    let mask = 0xff_00      // fine
    let bits = 0b1012       // error: `2` is not a binary digit

See docs/spec/01-lexical.md.",
    ),
    (
        "no-where-clause",
        "\
Wizzy has no `where` clauses.

Trait bounds are written inline, as `T: Ord`. A condition on a `match` arm is
an `if` guard. Those two existing forms cover the jobs `where` does elsewhere.

See docs/decisions/0056-reserved-ledger.md.",
    ),
    (
        "no-defer",
        "\
Wizzy has no `defer` statement.

Cleanup belongs to the value that requires it: bind a `resource`, and every
path out of its scope closes it automatically. This includes early return,
`break`, `continue`, and error propagation.

See docs/spec/12-resources.md.",
    ),
    (
        "no-user-traits",
        "\
Wizzy has no `trait` or `impl` declarations. The mechanism it has is an
`interface`: a named set of function signatures, which a type meets only where a
`conform` block says so. The functions in that block are ordinary functions, called
by name or by dot like any other, so there is no second way to call a function.

Show, Eq, Ord, Hash, Transfer, and Copy are structural properties the compiler
derives. A type cannot replace their meaning with code, so a reader never has to hunt
for a hidden equality, ordering, hash, or display implementation.

See docs/spec/10-traits.md and
docs/decisions/0133-an-interface-is-conformed-to-explicitly.md.",
    ),
    (
        "requirement-body",
        "\
An interface lists signatures; it holds no function bodies. Each type that meets the
interface supplies its own body in a `conform` block:

    interface Describe {
        fn describe(value: Self) -> String
    }

    conform Point to Describe {
        fn describe(point: Point) -> String {
            \"({point.x}, {point.y})\"
        }
    }

There are no default implementations, so what a conforming type does is always
written in that type's own conformance.

See docs/spec/10-traits.md.",
    ),
    (
        "expected-requirement",
        "\
The body of an `interface` holds only function signatures, one per line, each
starting with `fn` and with no body. Types, constants, and helper functions belong at
the top level of the module.

See docs/spec/10-traits.md.",
    ),
    (
        "expected-implementation",
        "\
The body of a `conform` block holds only the functions that implement its interface's
requirements. A helper they share is an ordinary function at the top level of the
module, which the implementations call like any other function.

See docs/spec/10-traits.md.",
    ),
    (
        "pub-conformance",
        "\
A conformance has no visibility. Whether a type meets an interface is one answer for
the whole program, so it holds in every module that can name both the type and the
interface. The functions inside a `conform` block keep their own `pub`, like any
other function.

See docs/spec/10-traits.md and
docs/decisions/0133-an-interface-is-conformed-to-explicitly.md.",
    ),
    (
        "requirement-receiver",
        "\
Every requirement takes the conforming type first, as `value: Self` or
`value: inout Self`. That parameter is what a dot call dispatches on, and its type
selects the implementation a call through a bound reaches.

See docs/spec/10-traits.md.",
    ),
    (
        "generic-requirement",
        "\
A requirement takes no type parameters of its own: once a conformance is chosen, its
implementation is one function with no type left open. Give the interface the
parameter instead, as in `interface Decode<T>`, which each conformance and bound
supplies.

See docs/spec/10-traits.md.",
    ),
    (
        "requirement-default",
        "\
A requirement's parameters take no defaults: a call through the interface supplies
every argument, whichever implementation it reaches.

See docs/spec/10-traits.md.",
    ),
    (
        "reserved-interface-name",
        "\
An interface never takes the name of a derived trait (Show, Eq, Ord, Hash, Transfer,
or Copy), declared or imported under it, so a bound such as `T: Ord` always means the
trait, never an interface a reader would have to look up. `Data` is reserved the same
way, for `Shared` and graph domains.

See docs/spec/10-traits.md.",
    ),
    (
        "interface-as-type",
        "\
An interface is not a type, so no value has an interface as its type. A function that
takes any conforming type takes a type parameter bounded by the interface:

    fn show<T: Describe>(value: T) -> String {
        value.describe()
    }

See docs/spec/10-traits.md.",
    ),
    (
        "not-an-interface",
        "\
`conform` names an interface after `to`, and an interface bound names an interface;
this names a type or a derived trait. A type's behavior comes from functions, and the
derived traits Show, Eq, Ord, Hash, Transfer, and Copy are structural, so no
conformance supplies them.

See docs/spec/10-traits.md.",
    ),
    (
        "conformance-target",
        "\
A conformance names a struct, an enum, or a built-in type, then exactly that type's
own parameters, in order, each with the bounds the conformance needs:

    conform Pair<T: Describe> to Describe { ... }

The parameters stand for the type's own, so the conformance covers the type for every
argument. `conform List<Int> to Describe` declares a parameter named `Int`; it does
not conform the one instance `List<Int>`.

See docs/spec/10-traits.md.",
    ),
    (
        "missing-requirement",
        "\
A conformance supplies one function for every requirement of its interface. Write the
missing function in the `conform` block, with the requirement's name and signature,
`Self` read as the conforming type:

    conform Point to Describe {
        fn describe(point: Point) -> String {
            \"({point.x}, {point.y})\"
        }
    }

See docs/spec/10-traits.md.",
    ),
    (
        "unknown-requirement",
        "\
A `conform` block holds the functions its interface requires and nothing else, so a
function in it that implements no requirement would assert nothing about the
conformance. A helper belongs at the top level of the module, where the
implementations call it like any other function.

See docs/spec/10-traits.md.",
    ),
    (
        "duplicate-implementation",
        "\
A requirement has one implementation in a conformance. Two functions with its name in
one block would give a call through the interface two meanings.

See docs/spec/10-traits.md.",
    ),
    (
        "requirement-mismatch",
        "\
An implementation has its requirement's signature, with `Self` read as the conforming
type and the interface's parameters as the conformance's arguments: the same parameter
types, `inout` marks, parameter names after the receiver, and result, and no defaults
or type parameters of its own. A labelled call then reads the same through a bound
and on a concrete type.

A function the requirement takes as a parameter is lent for the call: a caller through
the interface may pass a closure that captures its own variables, so an implementation
calls it, and never stores it, returns it, or captures it in a closure.

See docs/spec/10-traits.md.",
    ),
    (
        "ceiling-exceeded",
        "\
A requirement's `uses` clause is a ceiling every implementation stays under, and a
requirement with no clause admits no authority. The check runs where the conformance
is declared: a call through the interface is checked against the ceiling alone, so an
implementation that reached further would exercise authority no caller agreed to.

Widen the requirement's clause, which changes the interface for every implementation
and caller, or move the extra work out of the implementation.

See docs/spec/10-traits.md and docs/decisions/0080-uses-projects-nominal-captures.md.",
    ),
    (
        "duplicate-conformance",
        "\
A type conforms to an interface in one place in a program. A second `conform` for the
same type and interface would leave the implementation a call through the interface
reaches up to the order the compiler read them, so the second is refused wherever the
two are declared.

Interface arguments tell interfaces apart: `ConvertsTo<AppError>` and
`ConvertsTo<CliError>` are two interfaces. `Box<T> to Into<T>` and
`Box<T> to Into<Int>` are one pair, because `T` can be `Int`.

See docs/spec/10-traits.md and
docs/decisions/0133-an-interface-is-conformed-to-explicitly.md.",
    ),
    (
        "foreign-conformance",
        "\
A conformance is declared with the type or with the interface: in the package that
owns one of them. Every module of a program is one package until packages land, so a
program conforms its own types to any interface, and any type to its own interfaces.
A type the program declares, written directly as an interface argument, owns the
conformance too: `conform ParseError to ConvertsTo<AppError>` belongs to the program
that declares `AppError`. An import alias owns nothing, and neither does a standard
container around the program's type, as in `ConvertsTo<List<AppError>>`.

A conformance between standard types and a standard interface belongs to none of
them, so the program wraps the type in a struct of its own and conforms that.

See docs/spec/10-traits.md and
docs/decisions/0158-a-local-interface-argument-owns-its-conformance.md.",
    ),
    (
        "derived-conformance",
        "\
A conformance to `std.json`'s `Json` is written by hand. The compiler derives every
type's JSON encoding from its declaration, and each type has exactly one: `as \"key\"`
on a field is the only thing a declaration can change about it.

A program that needs another shape for a document converts its value into a type
whose encoding is that shape, such as a struct declared for the purpose or
`json.Value`, with an ordinary function.

See docs/spec/10-traits.md and docs/decisions/0159-json-preserves-optional-states.md.",
    ),
    (
        "missing-conversion",
        "\
`try` propagates an error out of a function whose error type is another type, and the
propagated type does not conform to `ConvertsTo` of the function's. A propagated error
becomes the function's through exactly one conformance to the prelude's
`ConvertsTo<Target>`, which `try` calls on the `Err` path only:

    conform ParseError to ConvertsTo<AppError> {
        fn convert(error: ParseError) -> AppError {
            AppError.Usage(\"not a number\")
        }
    }

Declare that conformance, with the error type or with the target, or handle the error
where `try` is written. There is no built-in list of errors that convert.

See docs/spec/07-errors.md and
docs/decisions/0158-a-local-interface-argument-owns-its-conformance.md.",
    ),
    (
        "ambiguous-conversion",
        "\
`try` found two conformances that convert this error into the function's error type.
A conversion is never chosen by import or declaration order, so `try` names both and
converts through neither; the second declaration is also `duplicate-conformance`.
Remove one of them.

See docs/spec/07-errors.md and docs/spec/10-traits.md.",
    ),
    (
        "interface-bound-place",
        "\
An interface bound goes on a function's or a conformance's type parameter, where a
call can go through it. The parameters of a struct, an enum, or an interface take
derived traits only: nothing calls through them.

See docs/spec/10-traits.md.",
    ),
    (
        "bounded-close",
        "\
A resource's `close` runs wherever the resource is cleaned up: at the end of a scope,
on every exit, and while a panic unwinds. No call is written there to choose the
conformances an interface bound asks for, so a `close` takes no interface bound,
neither its own nor one its conformance gives it.

Call the bounded function before the value is closed, or keep what `close` needs in the
resource itself.

See docs/spec/10-traits.md and docs/spec/12-resources.md.",
    ),
    (
        "bounded-fn-value",
        "\
A function with an interface bound is called, never passed as a value. Each call
passes the conformances its types meet the bound with, chosen where the call is
written, and a function type such as `fn(Point) -> String` has no place to carry
them.

Pass a closure that makes the call instead:

    values.map(fn(value) { describe(value) })

See docs/spec/10-traits.md and docs/spec/05-functions.md.",
    ),
    (
        "no-unsafe",
        "\
Wizzy has no `unsafe` escape hatch.

Operations with foreign authority live behind one of two declared boundaries: an
isolated `component`, or a generated, contract-checked native binding. Each boundary
records what the program trusts and reports its evidence class; ordinary Wizzy code
does not locally suspend the language's guarantees.

See docs/decisions/0026-interop-components.md,
docs/decisions/0128-there-are-two-foreign-boundaries.md and
docs/decisions/0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md.",
    ),
    (
        "unsupported-boundary",
        "A `binding` or `component` declaration asks for a call the compiler cannot make.

A native binding reaches foreign code through a closed table of call shapes: at most
eight arguments, two of them floating, integers of at most 64 bits, and views and
strings that cross as pointers for the call. A component crosses by the canonical ABI.
The message names one closed reason: `shape`, `variadic`, `aggregate-by-value`,
`callback-context`, `callback-duration`, `async-canonical-abi` or `import-kind`.

    fn many(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int, g: Int, h: Int, i: Int)
        symbol \"many\"                 // unsupported-boundary: shape

Narrow the signature to a shape the table holds, or wrap the library in a function that
does. A missing shape is a stop, not a silent fallback.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "callback-suspends",
        "A callable that foreign code calls back may suspend.

A foreign call enters Wizzy without a scheduler turn, so the callable runs to completion:
it never parks, and cancellation waits until the foreign call returns. A callable whose
effects include `suspend`, such as one that joins a task, receives from a channel or
spawns one, cannot be entered that way. It is refused where it is handed over, whether it
is written there, named, or held in a local.

    let log = fn(line: String) {
        let _ = io.read_line()
    }
    let plugin = formatter.instantiate(log: log)   // callback-suspends: `log`

Hand foreign code a callable that only computes, and join or receive after the foreign
call returns.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "foreign-vocabulary",
        "A clause of a `binding` or `component` declaration names a word outside its closed set.

Each clause takes a fixed set of words: `abi c`, `trust` `trusted-native` or `opaque-native`,
`affinity` `any` or `loader`, `returns` one of `value`, `status`, `size-or-error`, `handle` or
`nullable-handle`, and `reentrancy none`. Nothing is read from a C header, so a word the set
lacks is not guessed at.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "foreign-unknown-clause",
        "A `binding` or `component` declaration has a clause its kind does not take.

A binding header takes `abi`, `trust`, `affinity`, `twin`, `error` and `resource`; a binding function takes `symbol`, `returns`, `callbacks`, `reentrancy` and `uses`; a component takes `world`. Any other word is refused by name, so a typo is never a silent default.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "foreign-duplicate-clause",
        "A clause that is written once appears twice in a `binding` or `component` declaration.

Each clause states one fact of the contract, and two of them could disagree, so the second is refused. A component's `world` is written once.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "foreign-missing-clause",
        "A `binding` or `component` declaration leaves out a clause its contract needs.

Every field of a binding contract is written, and nothing is read from a C header. A component names the WIT world it implements with `world \"package:namespace/world\"`.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "foreign-clause-shape",
        "A clause of a `binding` or `component` declaration has the wrong number or kind of words.

`symbol` takes one string, `callbacks` takes `none` or `<parameter> via <n> abort <integer>`, and the closed words take exactly one word each.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "expected-foreign-clause",
        "A line of a `binding` or `component` declaration is not a clause or a member.

The body holds one clause per line, a word followed by words, numbers and plain strings, and the declaration's members: `fn` in a binding, `fn`, `import` and `resource` in a component. A component resource holds only `fn` signatures.

    binding clock from \"libclock\" {
        abi c
        fn now() -> Int
            symbol \"clock_now\"
    }

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "foreign-string-hole",
        "A string of a `binding` or `component` declaration has a `{}` hole.

The library, the artifact, a `symbol` and a `world` are read before the program runs, so each is a plain string with nothing to interpolate.

    component plugin from \"plugin-{version}.wasm\" {    // error

Write the text out.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "foreign-symbol",
        "A `symbol` or `cleanup` string of a binding is not a C symbol.

A symbol is letters, digits and underscores, so the loader looks up exactly the name the contract wrote and nothing a shell or a path could add.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "foreign-return-mismatch",
        "A binding function's `returns` clause does not agree with its signature.

`status` pairs with `Result<(), E>`, `size-or-error` with `Result<Int, E>` where `E` is the header's `error` enum, `handle` with a declared resource, `nullable-handle` with that resource as an `Option`, and `value` with a scalar.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "component-world-form",
        "The `world` clause of a `component` declaration is not `package:namespace/world`.

The string names a WIT world, and the artifact's exported interfaces must sit under its package.

    component formatter from \"formatter.wasm\" {
        world \"wizzy:plugin/formatter\"      // package `wizzy:plugin`, world `formatter`
    }

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "duplicate-foreign-name",
        "A `binding` or `component` declaration declares one name twice.

Functions, imports and resources of one declaration are found by their names, so each is written once.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "component-import-denied",
        "A component artifact imports something its declaration does not list.

A component is instantiated with the Wizzy callables handed to `instantiate` and nothing else, so a guest that imports `wasi:filesystem/types` or `wasi:sockets/tcp` is refused by that name before any of its code runs. A guest that wants a clock or a file is handed a callable that does it.

    component plugin from \"plugin.wasm\" {
        world \"wizzy:plugin/formatter\"
        import log(line: String) uses io    // the only import the guest may have
    }

See docs/decisions/0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md.",
    ),
    (
        "component-world-mismatch",
        "A component artifact is not the world its declaration names.

The artifact must import exactly the declared imports and export exactly the declared functions and resource methods, with the declared canonical ABI types, and its exported interfaces must sit under the declared package. The message names what differs.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "component-digest-mismatch",
        "A component artifact is not the one the lock names.

The artifact's sha256 is checked against the lock before it is compiled, so a replaced file is refused rather than run.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "component-unlocked",
        "A component is instantiated by a launch that holds no lock for its artifact.

The launch says which artifact it may run by its digest; without one nothing is compiled.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "component-invalid",
        "A component artifact cannot be read or is not a valid component.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "component-primitive",
        "A program calls one of the primitives that a `component` declaration's generated wrappers use.

`component_instantiate`, `component_call` and `component_close` are how the wrappers reach the runtime. They are not part of the language, because a forged call could address an instance the program was never handed.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "native-primitive",
        "A program calls one of the primitives that a `binding` declaration's generated wrappers use.

`native_call` and `native_twin` are how the wrappers reach the runtime. They are not part of the language, because a forged call could address a symbol the contract never named.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "native-unlocked",
        "A program declares a `binding` and is launched with no lock entry for its library on this target.

The launch says which file may be loaded for a library and a target by its sha256; without an entry nothing is opened. The message names the library and the target.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "native-digest-mismatch",
        "A native library is not the file the lock names.

The library's sha256 is checked against the lock for this target before it is opened, so a replaced file is refused before any of its code runs. The message names the library, the target and both digests.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "native-library-invalid",
        "A native library named by the lock cannot be read or loaded.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "native-symbol-missing",
        "A native library has no symbol a `binding` contract names.

Every `symbol` and `cleanup` string is looked up when the library is opened, before `main` runs, so a contract that names something the library lacks is refused at launch rather than at the first call.

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "native-twin-none",
        "A simulated run reached a binding that declares `twin none`.

A simulation never loads native code. A binding whose calls must answer under simulation names a `twin`, a module of Wizzy functions with the binding's signatures; one that declares `twin none` is refused when its first function is called.

    binding clock from \"libclock\" {
        twin none                  // native-twin-none in a simulated run
    }

See docs/spec/15-foreign-boundaries.md.",
    ),
    (
        "no-pointers",
        "\
Wizzy has no pointer or reference types and nothing to dereference.
`*p`, `&raw const p` and `&raw mut p` are refused; their operands are still
checked. `raw` is an ordinary name, so an inout argument `&raw` is valid.

A value is passed as itself. A function that changes its caller's value takes
the parameter `inout`, and the caller marks the argument with `&`:

    fn bump(counter: inout Int) {
        counter += 1
    }

    bump(&count)

Foreign memory stays behind a component boundary or a generated native binding.

See docs/spec/05-functions.md and
docs/decisions/0128-there-are-two-foreign-boundaries.md.",
    ),
    (
        "no-operator-overloading",
        "\
Operators are built in and never run user code.

Arithmetic works on numbers, and comparison is structural, derived for your
types by the compiler. A math-flavored operation on your own type is an
ordinary function, which UFCS reads in operator order:

    fn plus(a: Vector, b: Vector) -> Vector {
        Vector(x: a.x + b.x, y: a.y + b.y)
    }

    let sum = v1.plus(v2)

See docs/spec/04-expressions-and-control-flow.md and
docs/decisions/0021-calls-and-constants.md.",
    ),
    (
        "comparison-chain",
        "\
Comparisons chain in one direction only.

`a < b <= c` means `a < b && b <= c`, with `b` evaluated once, and so does
`a > b >= c` the other way. A chain that changes direction, or that includes
`==` or `!=`, has no reading a reader can trust at a glance:

    low < x > high          // error: comparison-chain
    a == b == c             // error: comparison-chain

Join those comparisons with `&&` instead, naming the shared operand twice:

    low < x && x > high
    a == b && b == c

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "try-needs-result",
        "\
`try` works on a `Result`, and only inside a function that returns one.

`try` is a prefix, not a suffix, and it means \"give me the `Ok` value or return
the `Err` from here\":

    fn load(path: String) -> Result<Config, fs.Error> uses fs.read {
        let text = try fs.read_text(path)
        parse(text)
    }

There are no exceptions in Wizzy, so a failure is always a value in a type, and
always visible in the signature.

See docs/spec/07-errors.md.",
    ),
    (
        "try-newline",
        "\
`try` takes the expression on the same line.

    let text = try fs.read_text(path)

A `try` alone at the end of a line would make the next line's meaning depend on
what came before it, which is exactly the ambiguity newline-terminated
statements exist to remove.

See docs/spec/07-errors.md.",
    ),
    (
        "non-exhaustive",
        "\
A `match` does not cover every case.

Exhaustiveness is checked structurally, and the error names a value that would
reach no arm. Add an arm that covers that value.

    match result {
        Ok(v) => v
        Err(e) => 0
    }

`_` covers the rest when you genuinely mean the rest.

See docs/spec/06-pattern-matching.md.",
    ),
    (
        "irrefutable-let-pattern",
        "\
An `if let` or `while let` pattern matches every value of its type.

`if let PAT = EXPR` is worth writing because the pattern can fail and the
`else` runs when it does. A pattern that always matches, such as a plain name,
a tuple, or a struct, never fails, so the test is a binding in disguise:

    if let Point(x, y) = point { }      // error: irrefutable-let-pattern
    let Point(x, y) = point             // what it means

A `while let` whose pattern always matches never stops on it: write `loop`
with a `let` inside, and leave it with `break`. `match` stays the construct
that covers every case.

See docs/spec/06-pattern-matching.md.",
    ),
    (
        "unreachable-arm",
        "\
An arm can never be reached: an earlier one already covers everything it
matches.

Arms are tried in order, so a `_` or a bare binding before a specific pattern
swallows it. Move the specific case up.

See docs/spec/06-pattern-matching.md.",
    ),
    (
        "unused-result",
        "\
A value was produced and thrown away.

In a language where errors are values, a discarded value is usually a discarded
error. If you really mean to drop it, say so:

    let _ = risky()

See docs/spec/07-errors.md.",
    ),
    (
        "inout-needs-ref",
        "\
An `inout` operation needs `&` where it names the caller's place.

    fn grow(xs: inout List<Int>) {
        xs.push(0)
    }

    grow(&items)

Mutation is always visible at the use site. That is the whole point of `inout`:
you never have to read a declaration to know whether your variable can change.

See docs/spec/05-functions.md.",
    ),
    (
        "amp-spacing",
        "\
The `&` writeback marker must touch the place to its right.

    grow(&items)

Write `&items`, not `& items`. Wizzy has no reference value or standalone address-of
operator; the flush spelling keeps `&` visibly attached to the place an `inout` call
temporarily owns.

See docs/spec/02-bindings-and-mutation.md.",
    ),
    (
        "ref-not-inout",
        "\
`&` was passed to a parameter that is not `inout`.

`&` is not a general reference operator: Wizzy has no references. It marks the
one place a call can write back into your variable, so it may only appear where
the callee asked for it.

See docs/spec/05-functions.md.",
    ),
    (
        "read-param-moved",
        "\
A `read` parameter was moved, returned, or taken apart.

The caller keeps what it passes to a `read` parameter, so the function may read
it, read its fields, and pass it to another `read` parameter, but never give it
away:

    fn count(handles: read List<Handle>) -> Int {
        handles.len()       // fine: `len` reads its receiver
    }

    fn keep(handles: read List<Handle>) -> List<Handle> {
        handles             // error: the list belongs to the caller
    }

Take the parameter by value if the function is meant to consume it.

See docs/spec/05-functions.md and docs/spec/12-resources.md.",
    ),
    (
        "read-pattern",
        "\
A `read` parameter is one plain name.

Binding parts of the argument to their own names would move them out of a value
the caller still owns. Read the parts through the name instead:

    fn label(handle: read Handle) -> String {
        handle.name
    }

See docs/spec/05-functions.md.",
    ),
    (
        "read-fn-value",
        "\
A function with a `read` parameter is called, never passed as a value.

A function type such as `fn(List<Handle>) -> Int` takes its arguments by value,
so it has no way to say that the caller keeps one. Pass a closure that makes the
call instead:

    groups.map(fn(group) { count(group) })

See docs/spec/05-functions.md.",
    ),
    (
        "else-on-its-own-line",
        "\
An `else` belongs on the line its `}` is on.

    if ready { go() }
    else { wait() }           // error

    if ready { go() } else { wait() }

Statements end at newlines, and a line continues onto the next only when it
ends inside a bracket, ends with an operator, `=`, `=>`, `,`, `.` or `?.`, when
the next line starts with `.`, `?.` or an operator that cannot begin an
expression, or when the next line of a `fn` or `test` header starts with `->`,
`uses` or `{`. None of those reaches an `else`, so the newline ends the `if` and
the `else` starts a statement of its own.

The compiler reads it as the `else` you meant anyway, so the rest of the file
is still checked, and `wzi fix` can join the two lines for you unless a comment
lies between them.

See docs/spec/01-lexical.md.",
    ),
    (
        "escaping-capture",
        "A closure that outlives the frame it was written in captures copies, so a write
to one would never be visible outside it.

    fn make() -> Handler {
        var count = 0
        Handler(on: fn() { count += 1 })    // error
    }

A closure is escaping when whatever receives it can keep it: a struct field, an
enum payload, a list, a return value, or a parameter the callee stores rather
than only calls. A closure that is only called during the call it was passed to
is non-escaping, and may capture and mutate freely:

    var total = 0
    let running = scores.map(fn(s) {    // fine
        total += s
        total
    })

For state that has to live longer, take and return it instead of mutating a
capture, the reducer shape:

    fn(state: State, event: Event) -> State

See docs/spec/05-functions.md.",
    ),
    (
        "immutable",
        "\
A `let` binding cannot be reassigned.

    let total = 0
    total += 1        // error

    var total = 0
    total += 1        // fine

Immutable is the default because most bindings never change, and the ones that
do are worth spotting.

See docs/spec/02-bindings-and-mutation.md.",
    ),
    (
        "duplicate-binding",
        "\
A name is already defined in this scope.

Shadowing works, but it needs a new scope: an inner block, a match arm, a loop
body. Redefining a name beside its first definition is almost always a mistake
rather than an intention.

See docs/spec/02-bindings-and-mutation.md.",
    ),
    (
        "map-key-type",
        "\
This type cannot be a map key.

A key needs `Hash`, which includes `Eq` and copyability, all derived structurally: a type has
`Hash` exactly when everything it is built from has it. `Float` has no
`Hash`, so neither it nor anything containing one can be a key. Float's no-`Hash` boundary is deliberate: choose and normalize
an `Int` or `String` key that represents identity in this program.

Function types, tasks and channels have no `Hash`.

See docs/spec/10-traits.md.",
    ),
    (
        "copyable-type-argument",
        "A function's or a conformance's `<T>` means a copyable type, and this type argument may hold
a resource:

    fn wrap<T>(value: T) -> Wrapper<T> { Wrapper(inner: value) }

    wrap(file)    // `wrap` takes copyable values, and `File` is a resource

If the body uses each value exactly once, the function can take a resource. Its author writes
`resource` on the parameter, and the body is then checked as if the value might be linear:

    fn wrap<resource T>(value: T) -> Wrapper<T> { Wrapper(inner: value) }

A `<resource T>` still accepts `Int`. Struct, enum and interface parameters take any type
without a marker, so `Option<File>` and `Pair<File, Int>` need nothing from their authors.

See docs/spec/10-traits.md and docs/spec/12-resources.md.",
    ),
    (
        "close-signature",
        "A resource's `close` runs for every instance cleanup abandons, whatever its type arguments
hold, so it takes the resource over exactly the resource's parameters, each a type parameter
of its own used once, written `<resource T>` where the resource's parameter takes any type, and
with no bound the resource's parameter does not imply:

    resource Box<T> { item: T }
    fn close<T>(b: Box<T>) { ... }                  // refused: `Box<File>` could not be closed
    fn close(b: Box<Int>) { ... }                   // refused: it would run for `Box<File>` too
    fn close<T>(b: Box<Option<T>>) { ... }          // refused: the same
    fn close<resource T, U: Hash>(b: Box<T>) { ... }  // refused: `U` is not the resource's parameter
    fn close<resource T>(b: Box<T>) { ... }

    resource Sorted<T: Eq> { item: T }
    fn close<T: Hash>(s: Sorted<T>) { ... }         // refused: `Float` is `Eq` but has no `Hash`
    fn close<T: Eq>(s: Sorted<T>) { ... }

    resource Pair<A, B> { first: A, second: B }
    fn close<resource T>(p: Pair<T, T>) { ... }     // refused: one parameter in two places
    fn close<resource A, resource B>(p: Pair<A, B>) { ... }

See docs/spec/10-traits.md.",
    ),
    (
        "copy-bound",
        "`Copy` is not a bound a program writes. A function's or a conformance's `<T>` is copyable
already, and a struct's, an enum's or an interface's parameter is whatever its argument is.

    fn twice<T: Copy>(x: T) -> (T, T) { (x, x) }    // refused
    fn twice<T>(x: T) -> (T, T) { (x, x) }

`wzi fix` removes the bound.

See docs/spec/10-traits.md.",
    ),
    (
        "resource-with-copy-bound",
        "`Show`, `Eq`, `Ord` and `Hash` hold only for copyable types, so nothing that has one of them is
a resource, and a parameter cannot be `resource` and carry one.

    fn log<resource T: Show>(x: T) { ... }    // refused

Remove `resource` if the function needs the operation, or remove the bound if it needs to take
a resource.

See docs/spec/10-traits.md.",
    ),
    (
        "resource-type-parameter",
        "A struct's, an enum's or an interface's parameter takes any type already, so `resource` says
nothing there. The type's structure decides its linearity: `Pair<File, Int>` is linear because
a `File` is inside it, and `Pair<Int, Int>` is not.

    struct Pair<resource A, B> { ... }    // refused
    struct Pair<A, B> { ... }

`wzi fix` removes the marker. The marker belongs on a function's or a conformance's parameter.

See docs/spec/10-traits.md.",
    ),
    (
        "linear-slice",
        "A slice shares its list's storage in O(1), and a linear element cannot be shared, so a list whose
elements may be linear cannot be sliced. That includes a `List<T>` under `<resource T>`, since `T`
may be a resource at some call.

Take elements with `pop` or `remove`, or iterate the list by value. A function that slices takes
a plain `<T>`, and a slice is O(1) wherever it is allowed.

See docs/spec/03-types.md and docs/spec/10-traits.md.",
    ),
    (
        "missing-bound",
        "\
A type parameter is used for something its bounds do not allow.

A type parameter supports only what *every* type supports until its bound says
more:

    fn largest<T: Ord>(xs: List<T>) -> Option<T> { ... }

`Ord` and `Hash` each imply `Eq`, so `T: Ord` never needs `+ Eq` beside it.

A value that crosses to another task, a channel message or a spawned task's
result, needs `Transfer`: `Data` copies, and a resource made of transferable
parts moves. Functions, task and channel handles, and the root capability stay
on their task, and the message names the part that keeps the value there.

See docs/spec/10-traits.md and docs/spec/11-concurrency.md.",
    ),
    (
        "secret-equality",
        "`==` and `!=` do not apply to a `Secret`.

A comparison that stops at the first byte that differs takes longer the more of a guess
is right, and a program that answers it can be timed into revealing the secret byte by
byte. `secrets.equal` reads both operands in full whatever the first difference:

    secrets.equal(session.token, secrets.wrap(presented))

A `Secret` is not ordered or hashed either, since an order or a hash is a comparison by
another route, and it is neither `Data` nor `Json`, so it cannot be serialized. It shows
as `<redacted>` wherever a value is shown; `secrets.expose` is the one way to its text.

See docs/spec/13-effects.md and docs/decisions/0139-secrets-are-minted-under-their-own-effect.md.",
    ),
    (
        "set-element-type",
        "\
This type cannot be stored in a Set.

A set element needs `Hash`, which includes `Eq` and copyability, all derived
structurally. `Float`, functions, tasks and channels have no `Hash`, so neither they
nor anything containing one can be a set element. Add a `Hash` bound to a type parameter, or store a
stable Int or String identity instead.

See docs/spec/03-types.md and docs/spec/10-traits.md.",
    ),
    (
        "not-displayable",
        "\
This value has no text form, so it cannot go in a `{}` hole.

Interpolation is checked against `Show`, derived structurally. Function values,
tasks and channels have no `Show`.

See docs/spec/08-strings.md and docs/spec/10-traits.md.",
    ),
    (
        "const-expr",
        "\
This expression cannot appear in a module constant (a top-level `let`) or a
default argument.

Both are evaluated before anything runs, so they hold only what needs no
running code: literals, other constants, constructors, arithmetic, and lists,
maps and tuples of those. A function call, even to a pure function, a
closure, `spawn`, `scope`, or a read of a parameter or a runtime field is
refused. Compute such a value in the function that needs it.

See docs/decisions/0021-calls-and-constants.md.",
    ),
    (
        "multiline-string-opener",
        "\
A triple-quoted string begins its content on the line after its opening
delimiter. That boundary newline is syntax rather than part of the value, so
putting content beside the opener would make indentation and the first byte
special cases.

Move the content to the next line. Escapes and interpolation remain active.

See docs/spec/08-strings.md.",
    ),
    (
        "multiline-string-closer",
        "\
The closing delimiter of a triple-quoted string must be the first
non-whitespace text on its line. Its indentation defines how much leading
whitespace is removed from every content line.

Move the delimiter to its own indented position. Surrounding punctuation may
still follow it.

See docs/spec/08-strings.md.",
    ),
    (
        "multiline-string-indent",
        "\
A nonblank line in a triple-quoted string begins to the left of, or with
different whitespace from, the closing delimiter.

The closer's exact spaces-and-tabs prefix is removed from every nonblank line.
Indent this line by at least that same prefix, or move the closer left. Blank
lines need no prefix.

See docs/spec/08-strings.md.",
    ),
    (
        "bare-question",
        "\
`?` has one type-level job and two expression-level compound forms.

After a type, it means `Option`: `User?` is `Option<User>`. In an expression,
use `a ?? fallback` to unwrap an option with a default, `a?.field` to
short-circuit a member access, or prefix `try` to propagate a `Result` error.

See docs/spec/01-lexical.md and docs/spec/03-types.md.",
    ),
    (
        "optional-type-nesting",
        "\
`??` is one token: the or-else expression operator. It cannot also be two
optional-type suffixes.

Keep the outer layer explicit when an optional is itself optional:

    Option<Int?>

`wzi fmt` uses the same rule, so it never writes text the lexer would read as
an operator.

See docs/spec/03-types.md.",
    ),
    (
        "map-entry-needs-a-key",
        "\
A map literal is a list of `key: value` pairs, so an entry written without a key
has nothing to store the value under.

An empty map is constructed rather than written as a literal, because a literal with
no entries names neither the collection nor its key and value types:

    var counts = Map<String, Int>()

Non-empty maps still use literals such as `[\"a\": 1]`. `Show` renders an empty map
as `[:]`, which is that form with nothing in it; a rendering is not a construction.

See docs/spec/03-types.md.",
    ),
    (
        "cannot-infer",
        "\
There is not enough information to know this type.

Inference is local and complete inside a function, but it never crosses a
signature: parameters and returns are always written. An empty list literal
needs either an annotation or a use that pins it down:

    var names: List<String> = []

An empty map states its types in its constructor: `Map<String, Int>()`.

A call to a function with an interface bound passes the conformance its type argument
meets the bound with, so that type must be settled where the call is written. When
nothing else settles it, write the type arguments:

    first_of<List<Point>, Point>(points)

See docs/spec/03-types.md and docs/spec/10-traits.md.",
    ),
    (
        "unknown-name",
        "\
No binding, function, constant, or type by that name is visible here.

If it lives in another module, import that module: `import path.to.module`
binds `module`, and `as` gives it another name. Wizzy has no ambient globals
beyond the prelude, so everything a file can reach is written at the top of it.

See docs/spec/09-modules.md.",
    ),
    (
        "unknown-method",
        "\
No function with that name takes this value as its first argument.

There are no methods in Wizzy: `x.f(y)` *is* `f(x, y)`, resolved among the
functions in scope whose first parameter type matches. So a \"method\" is missing
exactly when the function is missing or not imported.

See docs/spec/05-functions.md.",
    ),
    (
        "ambiguous-call",
        "\
More than one callable target could take this call.

A name may carry several functions when their first parameters tell them apart.
Two that could both take this argument are not distinguishable. A callable
struct field can also have the same dot spelling as an in-scope UFCS function.
The compiler will not guess in either case:

    import std.text
    import mine.text as mine

    text.render(page)      // say which
    mine.render(page)

    (handler.run)(page)    // call the field
    run(handler, page)     // call the UFCS function

For `value?.run(page)`, choose inside a `match`: neither non-optional spelling
preserves `None` short-circuiting by itself.

Within one module, two functions whose first parameters overlap are
`duplicate-name` where they are written, not here. This is the same question
asked at a call that can see both.

See docs/spec/05-functions.md.",
    ),
    (
        "ambiguous-variant",
        "\
One bare uppercase name can refer to more than one declaration in this module.

Two enum variants with that name are always ambiguous, even when an expected
type or call arguments appear to favor one: adding another enum must turn an
old use into an error, never silently retarget it. Write `Enum.Variant`.

When one struct and one variant share the name, labels, `..`, qualification,
and value-versus-call shape can distinguish them. A bare constructor value
needs an already-known compatible function or enum type; otherwise qualify the
variant or write the direct construction you mean.

Imported variants are never bare candidates; use
`binding.Enum.Variant`.

See docs/spec/03-types.md, docs/spec/06-pattern-matching.md, and
docs/decisions/0076-nullary-variants-are-values-not-calls.md.",
    ),
    (
        "private-item",
        "\
This item is not `pub`, so it is visible only inside the module that declares
it.

Module boundaries are the unit of privacy: everything is private by default, and
`pub` is the whole export list.

See docs/spec/09-modules.md.",
    ),
    (
        "private-in-public",
        "\
A `pub` item named a type that is private to the same module.

A public function's parameters and return, a public struct's fields, a public
enum's payloads and an annotated public constant's type are all part of what the
module exports. A private type in one of them is exported with it: the importing
module is refused the name and can still hold a value of it, and read every
field. Privacy that one public function undoes is not privacy.

Mark the type `pub`, or take the item off the module's surface.

See docs/spec/09-modules.md.",
    ),
    (
        "private-effect",
        "\
This effect is declared but not `pub`, so it cannot be named from another
module.

Effects are declared like anything else (the compiler hard-codes no list of
them) which means they follow the same visibility rules.

See docs/design/effects.md.",
    ),
    (
        "fmt-unstable",
        "\
`wzi fmt` refused to rewrite a file.

The formatter checks its own output: it re-lexes and re-parses what it produced
and compares the syntax tree and every comment against the input. When they
differ it hands your file back untouched and reports this instead of writing a
corrupted one.

This is a formatter bug. Please report it with the file.

See docs/design/tooling.md.",
    ),
    (
        "duplicate-import",
        "\
Two imports bind the same name.

An import binds the name after `as`, or else the last segment of its path, so
`import std.io` and `import net.io` both bind `io`. The second is an error
rather than a silent shadow, because every name in a file traces to one import
line. Give one of them its own name:

    import std.io
    import net.io as net_io

See docs/spec/09-modules.md.",
    ),
    (
        "import-name-taken",
        "\
An import binds a name this module already declares.

`import geometry` binds `geometry`, so a function, constant, or type of that
name in the same file would give one name two meanings. Name the import with
`as`, or rename the declaration:

    import geometry as shapes

See docs/spec/09-modules.md.",
    ),
    (
        "redundant-import-alias",
        "\
An `as` clause repeats the name its import already binds.

Without `as`, an import binds the last segment of its path, so
`import std.fs as fs` says `fs` twice. `as` is for a different name, such as
`import compiler.diagnostics as diag`. `wzi fix` removes a repeating clause
and never touches a rename.

See docs/spec/09-modules.md.",
    ),
    (
        "no-glob-imports",
        "\
An import names one module or one type, and binds one name.

There are no glob imports (`import std.fs.*`) and no selective imports
(`import std.fs.{read_text, write_text}`). Import the module and qualify what it
declares, so every name in a file traces to one import line:

    import std.fs

    let text = try fs.read_text(path)

See docs/spec/09-modules.md.",
    ),
    (
        "duplicate-name",
        "\
Two functions under one name cannot be told apart.

A name carries as many functions as their *first parameters* distinguish. Two
whose first parameters could both accept the same value are not distinguishable,
and Wizzy will not pick by declaration order:

    fn describe(p: Pixel) -> String { \"pixel\" }
    fn describe(s: Sound) -> String { \"sound\" }     // fine, disjoint

    fn render(p: Pixel) {}
    fn render(p: Pixel, scale: Int) {}               // duplicate-name

The second pair differs only after the first parameter, which is what defaults
and labels are for:

    fn render(p: Pixel, scale: Int = 1) {}

A type parameter accepts everything, so `f(n: Int)` and `f<T>(x: T)` overlap;
so does a second function with no parameters at all, which has nothing to
resolve on. That is why `main` is always alone under its name.

See docs/spec/05-functions.md.",
    ),
    (
        "ambiguous-name",
        "\
A name that carries several functions was used where only one can go.

Overloading is resolved by the first argument, so a name used as a *value* has
nothing to resolve on: there is no one function to take.

    let f = describe            // ambiguous-name: which one?
    let f = fn(p: Pixel) -> String { describe(p) }

The same error appears at a call whose first argument cannot be found: every
argument labelled, and no label naming any candidate's first parameter. A label
is the parameter's real name, so the fix is to use one that exists, or to pass
the first argument by position.

See docs/spec/05-functions.md.",
    ),
    (
        "no-overload",
        "\
The arguments do not fit any function with this name.

A name carries as many functions as can be told apart by their first parameter,
so this is a report about all of them at once: not one of them takes what was
passed. The error lists what each expected.

    fn describe(p: Pixel) -> String { \"pixel\" }
    fn describe(s: Sound) -> String { \"sound\" }

    describe(1)        // neither takes an Int

Writing a `describe(n: Int)` is one answer; converting the argument is the
other.

See docs/spec/05-functions.md.",
    ),
    (
        "type-mismatch",
        "\
Two types had to be the same and were not.

Wizzy has no implicit conversions at all: not `Int` to `Float`, not anything to
`String`. `Float(n)` and `Int(x)` convert explicitly, and interpolation is how a
value becomes text.

See docs/spec/03-types.md.",
    ),
    (
        "main-signature",
        "\
A program has exactly one entry, written one of four ways:

    fn main()
    fn main() -> Result<(), E>            // where E: Show
    fn main(caps: Caps)
    fn main(caps: Caps) -> Result<(), E>  // where E: Show

`Caps` is the root capability, minted by the launch that authorized the run and
passed by value. It takes no label, no default, and no `inout`, and `main` is
never generic.

Program arguments come from `std.env`. `Err` writes the shown error to stderr and
exits with code 1; `main` returns no integer.

See docs/spec/09-modules.md.",
    ),
    (
        "test-signature",
        "\
A test took something other than the one parameter a test may take.

A test takes nothing, or the root capability of its run:

    test \"an empty directory lists nothing\" (caps: Caps) {
        let dir = fs.read_only(caps, \".\").unwrap()
        ...
    }

The parameter is one name of type `Caps`, with no `read`, no `inout` and no default.
The test runner mints it for the run, under the allowances the run was given. Anything
else a test needs it builds in its body.

See docs/spec/09-modules.md.",
    ),
    (
        "hole",
        "\
`???` is a typed hole: a piece of program you have not written yet.

It is a *warning* rather than an error, because a body in progress is not a
broken one. Everything around it is still checked, and the message says what
type belongs there, or says that nothing has pinned one down yet, which is
also an answer rather than a failure.

Run `wzi query fits --file PATH --line LINE --column COLUMN` with the position
shown in the diagnostic. The compiler ranks candidates that have that type
already or can return it. The same `fits` question is available in `wzi serve`
and `wzi mcp`, which accept zero-based positions.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "missing-arg",
        "\
A call left out a parameter that has no default.

Wizzy has no implicit values: a parameter is supplied at the call, or it
declares a compile-time-evaluable default and every call may omit it. There is
no third case, so this is always one of those two edits.

See docs/spec/05-functions.md.",
    ),
    (
        "unknown-field",
        "\
This struct, or this labeled enum variant, has no field by that name.

Field names are fixed at the declaration (there is no dynamic access and no
way to add one later) so the set this could be is written down in one place.

See docs/spec/03-types.md.",
    ),
    (
        "unknown-label",
        "\
An argument was labelled with a name the callee does not have.

Labels are the parameter's own name, checked against the declaration; they are
optional at the call and never rename anything. Built-in functions take
positional arguments only.

See docs/spec/05-functions.md.",
    ),
    (
        "update-base",
        "\
A struct update's base is not its first argument, or appears twice.

`Type(..base, field: value)` evaluates the base first and once, then the
replacements left to right, so the base is written first and only once:

    let moved = Point(..start, x: 10)

See docs/spec/03-types.md.",
    ),
    (
        "update-target",
        "\
`..base` was written in a call that does not construct a struct.

Only a struct has a compiler-defined update. A function, an enum variant, or a
function value takes ordinary arguments:

    let moved = Point(..start, x: 10)   // a struct: fine
    let shifted = shift(..start)        // update-target

See docs/spec/03-types.md.",
    ),
    (
        "duplicate-arg",
        "\
One parameter, or one struct field, was given twice.

Positional arguments fill parameters in order and labelled ones fill them by
name, so a label naming a parameter an earlier positional argument already
filled is this error rather than a silent overwrite.

See docs/spec/05-functions.md.",
    ),
    (
        "empty-match",
        "\
A `match` with no arms.

It cannot produce a value and cannot be exhaustive, so there is no type it
could have. A `match` over a type with no values is written with no arms in
some languages; here an empty `enum` is legal and its match still needs an arm.

See docs/spec/06-pattern-matching.md.",
    ),
    (
        "no-string-slice",
        "\
Strings are not bracket-sliceable because a bracket would hide its unit.

Use `text.slice(range)` for Unicode code points or `text.byte_slice(range)` for UTF-8
bytes. The byte form traps if either bound splits a code point. Lists still accept a
`Range` in brackets, including for assignment and inout paths.

See docs/decisions/0057-strings-count-characters.md.",
    ),
    (
        "bad-index",
        "\
This value cannot be indexed that way.

Lists take an `Int` or `Range`, maps take their declared key type (including
`Range` when that is the key), and strings are never bracket-indexed. String slices
name their units with `slice(range)` or `byte_slice(range)`. Indexing is not an
overloadable operator, so what each type accepts is fixed rather than something a
program can extend.

See docs/spec/03-types.md.",
    ),
    (
        "optional-place",
        "\
A `?.` path cannot be assigned to.

`a?.b` produces `None` when `a` is `None`, so a write through one would have
somewhere to go only sometimes, and an assignment that silently does nothing
is the bug `?.` exists to prevent. Match on the `Option` and write through the
binding.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "bad-format-for-type",
        "\
A format spec that its value's type cannot take.

`.N` fixes decimal digits, so it needs a `Float`; `x`, `X` and `b` render an
integer's digits, so they need an integer type; `,`, `+` and zero-padding are numeric.
And `,` groups decimal thousands, which base 16, base 2 and an exponent do not
have.

One spec, one diagnostic: a spec that breaks two of these rules is one mistake.

See docs/spec/08-strings.md.",
    ),
    (
        "bad-format-spec",
        "\
A character that is not part of the format-spec grammar.

The grammar is `[align][sign][0][width][,][.prec][type]`, and the type letters
are terminal: nothing follows them. Keeping it closed is what lets it be
extended later without changing what anything already written means.

See docs/spec/08-strings.md.",
    ),
    (
        "empty-range-pattern",
        "\
A range pattern whose start is past its end, which matches nothing.

An empty range is legal to *iterate*: `for i in 0..n` with `n == 0` runs its
body no times, and that is ordinary. As a pattern it is different: an arm that
can never match is an arm the author meant to write differently.

See docs/spec/06-pattern-matching.md.",
    ),
    (
        "wildcard-args",
        "\
`_` given arguments.

`_` matches anything and binds nothing, so there is no shape for arguments to
take apart. A variant's payload is matched by naming the variant.

See docs/spec/06-pattern-matching.md.",
    ),
    (
        "duplicate-effect",
        "\
This effect is already declared.

An effect is declared once, by the module owning the primitives that cause it,
and every other module reaches it by that path. Two declarations of one name
would make `uses` ambiguous about which is meant.

See docs/design/effects.md.",
    ),
    (
        "no-decrement",
        "\
Wizzy has no `--` operator.

`--` and `++` are reserved as tokens so that this message can exist rather than
`-` twice. Write `-= 1`.

See docs/spec/01-lexical.md.",
    ),
    (
        "unused-binding",
        "\
A name was bound and never mentioned again.

`_` discards a value without binding it. Prefix a real name with `_` when it
must remain referable but is intentionally unused: `let _reason = reason()` or
`for _index in 0..n`. It is a warning rather than an error because an
unfinished body is in progress rather than broken (the same reason `???` is
one) and `wzi check --deny-warnings` is what makes it fatal in CI.

Two exemptions, both because `_` would mean something else there: a parameter
is the caller's contract rather than the body's choice, and a linear binding is
its value's lifetime, so one never mentioned again is doing its whole job.

See docs/spec/01-lexical.md.",
    ),
    (
        "outside-loop",
        "\
`break` or `continue` outside a loop.

Both name the innermost enclosing loop, and there is not one here. A `match`
arm or an `if` inside a loop is still inside it; a closure body is not, because
the loop it was written in may have finished by the time it runs.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "no-block-comments",
        "\
Wizzy has no `/* ... */`.

Every comment is `//` to the end of the line. `/*` is reported by name rather
than read as the two arithmetic operators it otherwise is, because every
language a newcomer arrives from has block comments and the errors those two
operators produce are about anything but the mistake.

The text is taken as a comment regardless, so one mistake stays one diagnostic.

See docs/spec/01-lexical.md.",
    ),
    (
        "invalid-assign-target",
        "\
The left of an `=` is not a place.

A place is a variable, a field path, an index, or a tuple of those: something
with a location to write to. A call's result and a literal have none.

See docs/spec/02-bindings-and-mutation.md.",
    ),
    (
        "not-callable",
        "\
This value is not a function.

Calling is not an overloadable operator: a value is callable when its type is
`fn(..) -> ..`, and no user-written type can become callable by declaring
something.

See docs/spec/05-functions.md.",
    ),
    (
        "not-iterable",
        "\
`for` cannot walk this.

It iterates a `List`, `Set`, or `Deque` by element, `Bytes` by `Byte`, a `Map`
as `(key, value)` pairs in insertion order, or a `Range`. Set order is insertion
order and Deque order is front to back. A type cannot make itself iterable by `for`, so those
built-in forms are the whole set.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "reserved-type-name",
        "\
A declaration or a type import used a built-in type's name.

`Int`, the sized integers `Int8` to `Int128` and `Uint8` to `Uint128`, `Byte`,
`Float`, `Float32`, `Float64`, `Bool`, `String`, `Bytes`, `List`, `Map`, `Set`,
`Deque`, `Heap`, `Option`, `Result`, `ParseError`, `Utf8Error`, `Desc`, `FaultKind`,
`Task`, `Channel`, `Range`, `Caps`, `Fault`, `Secret`, `Denial`, `Delegated`, `Revoker`,
`Enforcer`, and `Never` are the language's own. Shadowing one would make a signature mean different things in
different modules, which is precisely what a type name must not do. Give the
import its own name with `as`.

See docs/spec/09-modules.md.",
    ),
    (
        "reserved-variant-name",
        "\
A variant took the name of a built-in conversion or constructor.

`Int(x)`, `Float(x)`, the sized numbers such as `Uint8(x)`, `Float32(x)`, `List()`,
`Map()`, `Set()`, `Deque()`, `Heap()` and `Bytes()` are calls the language owns, and
they have no qualified spelling. A bare variant of the same name would take the call
in its module and in every module that imports its enum, so `Int(bytes[at])` would
silently build the variant instead of converting. Name the variant for what it means,
such as `IntLiteral`.

See docs/spec/03-types.md.",
    ),
    (
        "duplicate-field",
        "\
A struct, or a labeled enum variant, declares one field name twice.

Fields are matched by name (at construction, in patterns, and in `.` access)
so two with one name would make every mention ambiguous.

See docs/spec/03-types.md.",
    ),
    (
        "duplicate-external-name",
        "\
Two fields of one struct, or two labels of one variant, would be written under the
same external name. A field's external name is its `as \"key\"` when it has one,
and its own name otherwise:

    struct User {
        name: String as \"id\"
        id: Int                    // error: `name` is already written as `id`
    }

A JSON object has one value per key, so the second field could never be read back.
Give one of them its own external name.

See docs/spec/03-types.md and docs/decisions/0159-json-preserves-optional-states.md.",
    ),
    (
        "external-name",
        "\
`as` after a field's type takes the name a format writes the field under, as a plain
string with at least one character:

    struct User {
        name: String as \"user_name\"
    }

The name is part of the declaration, so it cannot interpolate a value.

See docs/spec/03-types.md.",
    ),
    (
        "mixed-payload-labels",
        "\
A variant labels some of its payload values and not others.

A variant carries positional values or labeled fields, never both, so its
construction and its patterns have one shape:

    enum AppError {
        NotFound(path: String)                      // labeled
        Retry(Int)                                  // positional
        InvalidConfig(path: String, reason: String) // labeled
    }

Label every value or none.

See docs/spec/03-types.md.",
    ),
    (
        "duplicate-variant",
        "\
An enum declares one variant name twice.

A pattern names a variant, so two with one name would make the match ambiguous
and exhaustiveness unanswerable.

See docs/spec/03-types.md.",
    ),
    (
        "one-tuple",
        "\
A tuple has two or more elements. In an expression, parentheses group, so `(x)` is
`x`, and `(x,)` is this error. A type or a pattern has no grouping parentheses, so
`(Int)`, `(Int,)`, `let (x) = 1` and `let (x,) = 1` are this error too. Remove the
parentheses.

A one-element tuple would be a wrapper indistinguishable from what it wraps
everywhere except its type, and the trailing comma that spells it in some
languages is allowed everywhere in Wizzy, so it could not spell anything.

See docs/spec/04-expressions-and-control-flow.md.",
    ),
    (
        "noncanonical-name",
        "\
A declaration or binding does not use Wizzy's one canonical spelling.

Values, fields, effects, modules, filenames, and import bindings use
`snake_case`. Types, variants, and generic parameters use `UpperCamel`.
Local binders may add one leading underscore. Acronyms are words, so write
`HttpClient`, `parse_url`, and `Uuid`, not all-capital acronym runs.

Changing one token is unsafe because the same text can name different locals,
fields, overloads, or imports. A machine repair is offered only when the whole
project can be renamed as one checked transaction.

See docs/decisions/0075-naming-grammar-and-semantic-renames.md.",
    ),
    (
        "inhabitation-limit",
        "\
Deciding whether this declaration can hold a value needs more patterns of its
type arguments than one declaration may: 1024.

The compiler decides whether each struct and enum can hold a value at every
pattern of its arguments its fields apply it at. A declaration whose fields
pass its type parameters back to itself in a different order each time, with
an empty type among them, can reach every pattern of its parameters, twice as
many with each one. This is a program limit: the program is refused here.
Pass fewer type parameters on to the declaration in its own fields.

See docs/spec/09-modules.md#program-limits and
docs/decisions/0227-inhabitation-is-a-program-limit.md.",
    ),
    (
        "variant-case",
        "\
A lowercase name in a pattern always introduces a binding; it never resolves
to an enum variant from the expected type.

This error appears only when the enum expected at this exact pattern position
has the same variant ignoring case. Write the qualified `Enum.Variant` shown
in the diagnostic. In an unrelated pattern the same lowercase name remains an
ordinary binding.

See docs/spec/06-pattern-matching.md and
docs/decisions/0075-naming-grammar-and-semantic-renames.md.",
    ),
    (
        "foreign-word",
        "\
A word of this foreign declaration names a Wizzy item, and it is not a name,
or the type it names is one another word already names.

The compiler writes a `binding` or `component` as Wizzy functions and types
named by the declaration's words: its name, its functions, its resources and
its `twin`. Each must be letters, digits and `_`, starting with a letter or
`_`, and the declaration's name must give a type name that is not a built-in
type. The types are the declaration's own (`cells` gives `Cells`), a
component's instance (`CellsInstance`), each resource, and one per member that
takes or imports a function (`on_tick` gives `CellsOnTickCallback`, or
`...Import` in a component); no two may be the same. A parameter may not be
spelled like the receiver its wrapper takes first, since a call may label both:
`_binding` in a binding function, `instance` in a component function, and an
import may not be `_component`. Rename the word.

See docs/decisions/0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md.",
    ),
    (
        "reserved-word",
        "\
This word is reserved by a recorded language decision.

The diagnostic names whether the word belongs to an accepted future construct
or is held permanently to teach Wizzy's existing spelling. In either case it
cannot silently become a variable name.

See docs/spec/01-lexical.md.",
    ),
    (
        "keyword-name",
        "\
This word is active Wizzy syntax, so it cannot be used where a declaration or path
requires a name.

The parser keeps the word in the recovered syntax tree so one invalid name does not
hide the rest of the declaration. Rename the declaration and its semantic references;
the recovered tree does not make the program valid.

See docs/spec/01-lexical.md.",
    ),
    (
        "opaque-item",
        "\
`opaque` seals the representation of a nominal type. It may modify `struct`, `enum`, or
`resource`, after an optional `pub`; it does not modify functions, constants, tests, or
effects.

See docs/spec/03-types.md and
docs/decisions/0081-opaque-types-seal-construction.md.",
    ),
    (
        "sealed-representation",
        "\
A public opaque type may cross a module boundary, but its fields, variants,
constructors, and destructuring patterns may not. Use the public operations named by
the diagnostic. Inside the defining module the same declaration remains fully
transparent.

Across the boundary an ordinary opaque value is copyable exactly when its type arguments
are, and exposes none of
`Show`, `Eq`, `Ord`, `Hash`, `Data`, or `Transfer`; an opaque resource does not have `Copy` either.

See docs/spec/09-modules.md and
docs/decisions/0081-opaque-types-seal-construction.md.",
    ),
    (
        "opaque-copy-contract",
        "\
A public ordinary opaque type promises `Copy` across its module boundary, but its hidden
representation can contain a linear value.

Keep the hidden representation structurally copyable once its type parameters are: outside
its module, the type is copyable exactly when its type arguments are. Model linear hidden
state as an `opaque resource` with public operations from its defining module.

See docs/decisions/0081-opaque-types-seal-construction.md and
docs/decisions/0082-linearity-is-structural.md.",
    ),
    (
        "hidden-character",
        "\
A character that renders as nothing, or reorders the text around it, is in the source.

Source is what it renders. A bidirectional override in a comment can make a line read
as a different line, and a zero-width space inside a string makes two literals that
look identical compare unequal:

    let a = \"admin\"
    let b = \"ad\u{200B}min\"     // renders as \"admin\", is not

Wizzy's authority is read off the source by people, so a file that reads differently
from how it lexes is refused wherever the character sits: in a comment, a doc comment,
a string, a raw string, or between tokens. The fix depends on where it was. In a plain
string, spell it as its escape, which says the same thing visibly:

    let b = \"ad\\u{200B}min\"

A raw string has no escapes, so use a plain one. In a comment, remove it or name it in
words. The zero-width joiner and non-joiner are not hidden characters: an emoji
sequence and a Persian word are written with them.

See docs/spec/01-lexical.md and docs/decisions/0124-source-is-what-it-renders.md.",
    ),
];

pub fn explain(code: &str) -> Option<&'static str> {
    EXPLANATIONS
        .iter()
        .find(|(name, _)| *name == code)
        .map(|(_, text)| *text)
}

pub fn explain_with_request(
    request: &CompilerRequest,
    code: &str,
) -> Result<Option<&'static str>, CompilerError> {
    let meter = request.control();
    for (name, text) in EXPLANATIONS {
        if text_eq(meter, name, code)? {
            request.poll()?;
            return Ok(Some(*text));
        }
    }
    request.poll()?;
    Ok(None)
}

/// Every code that has a long-form explanation, sorted.
pub fn explained() -> Result<Vec<&'static str>, CompilerError> {
    crate::api::publish_unbounded(explained_with_request)
}

pub fn explained_with_request(
    request: &CompilerRequest,
) -> Result<Vec<&'static str>, CompilerError> {
    let meter = request.control();
    meter.work(1)?;
    let mut codes = Vec::new();
    let mut capacity = 0;
    for (name, _) in EXPLANATIONS {
        meter.work(1)?;
        push_admitting_shell(meter, &mut codes, &mut capacity, *name)?;
    }
    let items = u64::try_from(codes.len()).map_err(|_| meter.overflow_error())?;
    let key_bytes = EXPLANATIONS.iter().try_fold(0u64, |total, (name, _)| {
        meter.work(1)?;
        total
            .checked_add(u64::try_from(name.len()).map_err(|_| meter.overflow_error())?)
            .ok_or_else(|| meter.overflow_error())
    })?;
    meter.sort(items, key_bytes)?;
    codes.sort_unstable();
    meter.poll()?;
    Ok(codes)
}

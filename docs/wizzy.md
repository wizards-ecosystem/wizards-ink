# Writing Wizzy

This page teaches how to write correct, idiomatic Wizzy (`.wzi`) programs. Where it and
the [specification](spec/README.md) differ, the specification wins. Every program here
is a file the compiler's corpus runs, so each one checks and prints what is shown.

Write a change, then run these three commands from the project directory and repeat until
all three pass:

```sh
wzi fmt --check
wzi check --deny-warnings
wzi test
```

`wzi fmt` rewrites a file into the one canonical style. A diagnostic names a code, such as
`error[missing-effect]`, and `wzi explain <code>` prints the long form. `wzi fix` applies
the fixes the compiler can make by itself, above all `uses` clauses.

## A complete program

This command-line tool reads a file of orders, parses each order on its own task, totals
them in a `Map`, and propagates errors with `try`:

[examples/site/stock.wzi](../examples/site/stock.wzi)

From the repository root, `wzi run examples/site/stock.wzi` reads
`examples/site/stock.txt` (`pear 2, fig 5, pear 3, plum lots, fig 1`) and prints:

[examples/site/expected/stock.stdout](../examples/site/expected/stock.stdout)

`wzi test examples/site/stock.wzi` runs its two `test` blocks. The rest of this page
explains each form it uses, in the order a writer meets them.

## Bindings and values

A binding is `let`, or `var` when it will change. `=` assigns only to an existing `var`, so
a mistyped name is an error rather than a new variable. Types are inferred inside bodies;
annotate a binding only when nothing else fixes its type (`var orders: List<Order> = []`).
An inner block may shadow an outer name; redeclaring a name in the same block is an error.
Statements end at the newline. A line continues when it ends inside `(`, `[` or `{`, ends
with an operator or a comma, or the next line starts with `.`, `?.` or an infix operator.

Every ordinary type is a value: assigning, passing or returning a struct, list, map or
string gives the receiver its own copy, and no change is ever visible through another
name. There are no references or pointers.

[examples/site/intro.wzi](../examples/site/intro.wzi)

It prints:

[examples/site/expected/intro.stdout](../examples/site/expected/intro.stdout)

To change the caller's variable, declare the parameter `inout` and pass the place with `&`.
The argument must be a `var`, a field or index path into one (`&party.members[i]`), or
another `inout` parameter. In dot form the receiver needs no `&`: `xs.push(7)` is
`push(&xs, 7)`.

[examples/v0.1/inout.wzi](../examples/v0.1/inout.wzi)

A `read` parameter lends its argument for the call and leaves it with the caller; it
matters only for resources, which a by-value parameter takes away
([Resources](#resources-and-cleanup)).

`Int` is a 64-bit integer and `Float` a 64-bit float; `Int8` to `Int128`, `Uint8` to
`Uint128`, `Byte` and `Bool` complete the scalars. Numbers never mix implicitly: convert
with a call named after the type, `Float(n)` or `Uint8(n)`, whose `checked_` partner
returns an `Option`. Overflow, division by zero and a failed conversion panic, and each
has a `checked_` form for input you do not control. Integer division truncates toward
zero. The operators are `+ - * / %`, the bitwise `& | ^ ~ << >>`, the comparisons, which
are structural on every type that has them, and `&& || !`. `??` and ranges bind loosest,
so write `(m[k] ?? 0) + 1`. A prefix `-` or `!` touches its operand: `a - b` subtracts and
`a -b` is an error. A tuple `(1, "a")` is taken apart by a pattern, never by `.0`:
`let (low, high) = bounds`, and `(a, b) = (b, a)` swaps two `var`s.

## Functions and uniform call syntax

A function declares every parameter type and its result type; `-> T` is left out when it
returns nothing. Its body is a block whose last expression is the result, and `return`
leaves early. A function is declared at module level; a local function is a closure bound
with `let`. Parameters may have constant defaults, and any plain parameter may be passed
by label in any order after the positional ones, as the `clamp` test in
[Tests](#tests) does. Struct construction is a call whose labels are required.

There are no methods. `a.f(b)` calls `f(a, b)`: the candidates are this module's functions
and the `pub` functions of the module that declares `a`'s type, plus the prelude. So
`xs.len()`, `s.trim()` and your own `shape.area()` are the same mechanism, and you choose
the spelling that reads better:

[examples/site/idioms.wzi](../examples/site/idioms.wzi#norm)

`p.norm()` and `norm(p)` are the same call. One name may carry several functions when
their first parameters cannot be the same value, such as a `close` for each resource type.

## Text and interpolation

Every string interpolates `{expression}`, with an optional format after a colon: `.2`
decimals, a width (`5`), `<` to left-align, `0` to zero-pad. `{{` and `}}` are literal
braces. `"""` spans lines and `raw"..."` turns off escapes and holes. There is no string
`+`: build text by interpolation and lists of parts with `join`.

[examples/v0.1/strings.wzi](../examples/v0.1/strings.wzi)

It prints:

[examples/v0.1/strings.stdout](../examples/v0.1/strings.stdout)

`len` counts characters and `byte_count` counts UTF-8 bytes; `chars()` gives the
characters as a list, and `slice(range)` takes characters by position. A string is not
indexed with `[]`.

## Structs, enums and `match`

A `struct` has named fields and is built by a labeled call; `Point(x: 1, y: 2)`, or the
shorthand `Point(x, y)` when bindings carry the field names. `Type(..base, field: value)`
copies `base` with fields replaced. An `enum` has variants with positional payloads,
labeled payloads or none. A variant is bare when its enum is declared or imported here,
and `Shape.Circle(2.0)` always works. A payload-free variant is a value, `Empty`, never
`Empty()`.

[examples/v0.1/enums.wzi](../examples/v0.1/enums.wzi)

`match` is an expression and must cover every case; a missing case is a compile error
that names one. Arms are separated by newlines and take literals, ranges (`0..=4`),
alternatives (`6 | 7`), guards (`x if x >= 65`), struct patterns with `..` for the rest,
tuples and `_`:

[examples/v0.1/pattern_matching.wzi](../examples/v0.1/pattern_matching.wzi#ticket_price,main)

`if let Some(x) = value { }` and `while let Some(x) = next() { }` branch and loop on one
pattern. `if` is an expression when both branches are present, braces are always
required, and a condition takes no parentheses and must be a `Bool`.

Loops have one spelling each: `for pattern in iterable` over a list, set, deque, map
(`(key, value)` pairs in insertion order), `Bytes` or a range (`0..n` excludes `n`,
`0..=n` includes it, `(0..n).reversed()` counts down); `while condition`; and `loop` with
`break`. `break` and `continue` take no labels and no values; to leave nested loops,
put them in a function and `return`. Assigning to a `for` binder never changes the
collection: loop over `0..xs.len()` and write `xs[i]`.

## Collections

`List<T>` is written `[1, 2]`, `Map<K, V>` is written `["ada": 36]`, and an empty one
needs its type: `Map<String, Int>()`, `List<Int>()` or an annotated `[]`. `Set<T>`,
`Deque<T>` and `Heap<T>` are built with `Set<T>()` and the like. `xs[i]` panics out of
bounds and `xs.get(i)` returns an `Option`; `m[k]` is an `Option`, so a running count is
`m[k] = (m[k] ?? 0) + 1`. A key or set element must be `Hash`.

[examples/v0.1/collections.wzi](../examples/v0.1/collections.wzi)

It prints:

[examples/v0.1/collections.stdout](../examples/v0.1/collections.stdout)

Lists also have `pop`, `remove`, `truncate`, `extend`, `contains`, `index_of`, `sort` and `sort_by_key` (in
place), `sorted`, `reversed`, `sum`, `min`, `max`, `count`, `any`, `all` and `concat`; maps
have `keys`, `values`, `contains_key`, `remove` and `insert_if_absent`.

## Errors: `Result`, `Option` and `try`

Absence is `Option<T>`, written `T?`, with `Some(x)` and `None`; there is no null. A
recoverable failure is `Result<T, E>`, with `Ok(x)` and `Err(e)`. A bug panics: an index
out of bounds, overflow, division by zero, a failed `assert`, `panic("...")`. Ordinary
code cannot catch a panic.

`try expr` unwraps an `Ok` or returns the `Err` from the enclosing function, which must
return a `Result`. It is a prefix: one `try` covers a whole call chain, and two fallible
calls on one line need two. An error of another type converts through a conformance to the
prelude's `ConvertsTo<E>`, as `stock.wzi` converts `fs.Error`. `match` handles a failure
where it happens:

[examples/v0.1/errors.wzi](../examples/v0.1/errors.wzi#parse_port,parse_config)

`a ?? b` is `a`'s value or `b`, `a?.f()` calls through an `Option` and gives `None` when
`a` is `None`, and `unwrap`, `unwrap_or`, `is_some`, `is_none`, `is_ok`, `is_err` and
`map` complete the set:

[examples/v0.1/options.wzi](../examples/v0.1/options.wzi#find_user)

`main` may return `Result<(), E>`: an `Err` from it prints to standard error and exits
with code 1.

## Closures

`fn(x) { body }` is a closure, and its parameter types are inferred when the context
fixes them. A function type is written `fn(Int) -> Int`. A closure passed to a parameter
that only calls it may change the caller's `var`s; a closure that is stored, returned or
run on a task captures copies and may not assign to them (`escaping-capture`). For state
that lives on, take and return the value: `fn(state: State, event: Event) -> State`.

[examples/v0.2/effects.wzi](../examples/v0.2/effects.wzi#retry)

A parameter of a bare function type forwards whatever its argument does, so `retry` needs
only its own `time`. In a field, a result or a list element, a bare `fn` type means "does
nothing with authority"; a stored function that prints is typed `fn() uses io`.

## Interfaces and generics

A type parameter `<T>` admits copyable types; `<resource T>` admits resources too. A bound
asks for a derived trait, `Show` (interpolation), `Eq`, `Ord`, `Hash` or `Transfer`
(crossing to a task), joined with `+`. Nobody implements these: the compiler derives
them from the type's parts. `Copy` is never written.

[examples/v0.2/traits.wzi](../examples/v0.2/traits.wzi#largest,tally)

An `interface` declares functions over `Self`, and a type meets it only where a
`conform Type to Interface` block says so. There are no `trait`, `impl` or `where`
forms. A call through a bound reaches the conforming type's function:

[examples/v0.3/interfaces.wzi](../examples/v0.3/interfaces.wzi#Describe,Point,describe_all)

The prelude has two interfaces: `Iterator<T>` (`fn next(inout Self) -> T?`) and
`ConvertsTo<T>`, which `try` converts errors through.

## Effects and `uses`

An effect is a kind of authority a function may exercise: `io` to print, `fs.read` and
`fs.write` for files, `env` for arguments and variables, `time`, `random`, `secrets`,
`net.connect`, `net.listen`, `process`. A function's `uses` clause names exactly the
effects its body reaches, directly or through what it calls; a function with no clause
can exercise none. A private function's clause must match what the body does in both
directions; a `pub` function's clause is a ceiling and may reserve more. Effects are
sorted, and `uses fs` stands for every effect under `fs`.

[examples/v0.2/effects.wzi](../examples/v0.2/effects.wzi#score,cached,main)

You rarely write a clause: `wzi fix` writes and corrects them for the functions of the
root package. A function type's clause, its row, is written by hand:
`fn() -> Bool uses time`. A function returning a function writes the result's row first
and its own clause after it.

## Capabilities and `main(caps: Caps)`

`main` takes nothing, or one `caps: Caps`, the root capability a permitted launch hands
it; no expression can construct one. The standard modules narrow it into values that
carry less, and a function handed one holds exactly that: `fs.read_only(caps, path)` and
`fs.read_write(caps, path)` give an `fs.Dir`, and `env.vars(caps)`, `time.clock(caps)`,
`random.source(caps)`, `io.console(caps)`, `process.runner(caps)`, `net.host(caps, name)`
and `secrets.source(caps)` give the others. A capability enters a spawned task only as
`delegate(value)`, which the task opens with `receive`; `revocable(dir)` gives a copy and
a revoker that cuts it off.

[examples/v0.3/capabilities.wzi](../examples/v0.3/capabilities.wzi)

`wzi run examples/v0.3/capabilities.wzi --allow fs --allow io` prints:

[examples/v0.3/capabilities.stdout](../examples/v0.3/capabilities.stdout)

A closure stored in a function type with no `uses` may not capture a capability. Pass the
capability in as a parameter, type the function with the `uses` it needs, or delegate it
first and store the `Delegated` value. The ambient forms such as `fs.read_text(path)`
still work in a program that takes no `Caps`; narrowing protects what a collaborator can
reach, and it is not a sandbox.

## Resources and cleanup

A `resource` is a struct the world holds once: a file, a socket, a ledger. Using it by
value moves it, and a later use is `use-after-move`. Lend it with `inout` (`&ledger`) or
to a `read` parameter. Its module declares exactly one `fn close(r: T)`, which takes the
value apart with its constructor pattern.

[examples/site/resources.wzi](../examples/site/resources.wzi)

It prints:

[examples/site/expected/resources.stdout](../examples/site/expected/resources.stdout)

A named binding holds its value until its block ends, and a by-value parameter until its
function returns; a `read` or `inout` parameter is the caller's. Whatever is still live then is
cleaned up newest first, which for a resource is an implicit `close`. The same cleanup runs on
every exit: `return`, a failing `try`, `break`, `continue`, a panic or cancellation.
`let _ = value` cleans a value up on the spot. A temporary goes with what consumes it: passed to
a function, it is released when that call returns; iterated by `for`, when the loop ends.

[examples/v0.2/resources.wzi](../examples/v0.2/resources.wzi#combine)

`fs.File`, `net.Socket`, `net.Listener`, `process.Child` and `process.Pipe` are resources;
`fs.read_text` and `fs.write_text` open and close in one call.

## Tasks: `scope`, `spawn`, channels and `supervise`

`spawn expr` starts `expr` on a new green task and returns a `Task<T>`; `task.join()`
waits for its value. `spawn` is legal only inside a `scope` in the same function, and
leaving the scope waits for every task it started. There is no `async` or `await`: any
function may wait, and nothing is marked.

[examples/site/concurrency.wzi](../examples/site/concurrency.wzi)

It prints `[36, 49]`. A task captures copies of what it uses and moves in the resources it
uses, so it never shares mutable state with its parent. The first child to panic cancels
its siblings and the panic leaves the `scope`; an `Err` a task returns is just its value.
Tasks talk through a `Channel<T>` from `channel(capacity)`: `send`, `receive` (an `Option`,
`None` once closed and drained) and `close`. Capacity 0 is a rendezvous.

[examples/v0.2/concurrency.wzi](../examples/v0.2/concurrency.wzi#produce,sum_squares)

`supervise { body }` runs the body as its own task and is a `Result<T, Fault>`: a panic in
the body comes back as `Err(fault)` after the body has cleaned up, and the rest of the
program goes on. `fault.message()` describes it. `supervise restart(limit: n) { }` reruns
the body up to `n` more times.

[crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.wzi](../crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.wzi)

It prints:

[crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.stdout](../crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.stdout)

## Tests

`test "name" { }` is a declaration in any module, beside the code it checks. `assert
condition` and `assert condition, "message {x}"` fail the test, and a failed comparison
prints both sides. `wzi test` runs every test block; `wzi run` ignores them. A test that
needs authority takes the root: `test "name" (caps: Caps) { }`.

[examples/v0.1/tests.wzi](../examples/v0.1/tests.wzi)

`wzi test --filter text` runs the tests whose names contain the text, and `--json`
reports them as data.

## Modules and packages

`wzi new name` makes a project: `wzi.toml`, `src/main.wzi`, `tests/main_test.wzi`, and the
agent instruction files. Every file under `src/` and `tests/` is a module named by its
filename. Items are private unless marked `pub`. `import geometry` binds the module
`geometry`, `import geometry.Rect` binds one `pub` type, and `as` picks another name. The
standard library is always `std.`: `import std.fs` binds `fs`. There are no glob or
selective imports.

[crates/wizc/tests/programs/projects/shapes/src/geometry.wzi](../crates/wizc/tests/programs/projects/shapes/src/geometry.wzi)

[crates/wizc/tests/programs/projects/shapes/src/main.wzi](../crates/wizc/tests/programs/projects/shapes/src/main.wzi)

[crates/wizc/tests/programs/projects/shapes/tests/geometry_test.wzi](../crates/wizc/tests/programs/projects/shapes/tests/geometry_test.wzi)

`room.area()` reaches `geometry.area` because `geometry` declares `Rect`. The package file
names the package; `wzi add name` adds a dependency to it and pins it in `wzi.lock`, and
`import name.module` uses one:

[crates/wizc/tests/programs/projects/shapes/wzi.toml](../crates/wizc/tests/programs/projects/shapes/wzi.toml)

## The standard library

The prelude needs no import. A host module is imported as `import std.name`, and a
function that calls it declares the module's effect.

| Module | What it holds | Effect |
| --- | --- | --- |
| prelude | `print`, `panic`, `exit`, `List` (`push`, `pop`, `truncate`, `extend` and more), `Map`, `Set`, `Deque`, `Heap`, `Option`, `Result`, string and number functions, `channel`, `delegate`, `receive`, `revocable` | `io` for `print`, otherwise none |
| `std.io` | `io.print(console, text)`, `eprint`, `read_line`, `console(caps)` | `io` |
| `std.fs` | `read_text`, `write_text`, `read_bytes`, `write_bytes`, `exists`, `list_dir`, `read_only` and `read_write` (a `Dir`), `open_read` and the `File` resource | `fs.read`, `fs.write` |
| `std.env` | `args()`, `var(name)`, `vars(caps)` | `env` |
| `std.time` | `now_ms`, `monotonic_ms`, `sleep_ms`, `clock(caps)` | `time` |
| `std.random` | `int(low, high)`, `float()`, `source(caps)`; `wzi run --seed n` replays | `random` |
| `std.secrets` | `token`, `bytes`, `int` (a `Secret`), `wrap`, `equal`, `expose` | `secrets` for minting |
| `std.net` | `host(caps, name)`, `connect`, `listen`, `accept`, `read`, `write` | `net.connect`, `net.listen` |
| `std.process` | `runner(caps)`, `spawn`, `wait` and the `Child` and `Pipe` resources | `process` |
| `std.json` | `json.parse(text)` as a `Result<T, json.Error>`, `json.write(value)`; a field's `as "key"` names its JSON key | none |
| `std.http` | `serve`, `get`, `post_text`, `endpoint` over `std.net` | its `net` effects |
| `std.crypto`, `std.date`, `std.num`, `std.bytes`, `std.unicode` | SHA-256 and HMAC, UTC calendar arithmetic, wrapping and saturating arithmetic, endian reads and writes, display width | none |

Every signature, with its effect, is in the [prelude inventory](spec/prelude-inventory.md).

## The command line

| Command | What it does |
| --- | --- |
| `wzi new <name>` | Make a project directory with `wzi.toml`, `src/`, `tests/` and agent instructions |
| `wzi run [file] [-- args]` | Run `main`. `--allow <effect>` (such as `fs.read`, `fs`, `fs.read:/tmp`, `net.connect:host:443`) and `--deny-all` grant less than the program declares, and the launch is refused before `main` if that is not enough; a native binding `main` reaches runs under them only with `--allow native:<module>.<binding>`, and only such a binding's library is loaded; `--seed <n>` fixes `std.random` |
| `wzi check [file]` | Parse, resolve and type-check; `--deny-warnings` fails on warnings, `--format json` gives data |
| `wzi test [file]` | Run the test blocks; `--filter <text>`, `--json`, and `run`'s authority flags |
| `wzi fmt [path]` | Rewrite into the canonical style; `--check` only reports |
| `wzi fix [file]` | Apply the compiler's machine fixes, above all `uses` clauses, to the root package; `--check` only reports |
| `wzi capabilities [file]` | Report the authority of running the program, calling its public API and running its tests |
| `wzi explain <code>` | Print the long explanation of a diagnostic code |

## Habits from other languages

A model trained on other languages writes these forms. Each "you write" line is a refused
program in the corpus, and each "write" line comes from
[`idioms.wzi`](../examples/site/idioms.wzi), which runs.

| You write | `wzi check` says | Write |
| --- | --- | --- |
| [line](../crates/wizc/tests/programs/refusals/a_copy_is_not_an_alias.wzi#no-string-plus) | error[no-string-plus]: `+` is numeric: combine strings with interpolation: "{a}{b}" | [line](../examples/site/idioms.wzi#no-string-plus) |
| [line](../crates/wizc/tests/programs/refusals/habits_from_other_languages_are_refused.wzi#bare-question) | error[bare-question]: `?` marks an optional type; in an expression use `??`, `?.`, or prefix `try` | [line](../examples/site/idioms.wzi#bare-question) |
| [line](../crates/wizc/tests/programs/refusals/habits_from_other_languages_are_refused.wzi#expected-item) | error[expected-item]: expected an item: `import`, `struct`, `enum`, `interface`, `conform`, `fn`, `let`, or `test` | [line](../examples/site/idioms.wzi#async): any function may wait |
| [line](../crates/wizc/tests/programs/refusals/habits_from_other_languages_are_refused.wzi#expected) | error[unknown-name]: cannot find `await`, then error[expected]: expected a newline to end the statement | [line](../examples/site/idioms.wzi#spawn-outside-scope)<br>[line](../examples/site/idioms.wzi#await) |
| [line](../crates/wizc/tests/programs/fixits/path_colons.wzi#no-path-colons) | error[no-path-colons]: Wizzy paths are written with `.`: `std.io`, not `std::io` | [line](../examples/site/idioms.wzi#no-path-colons) |
| [line](../crates/wizc/tests/programs/faucet/word_operators-01.wzi#no-word-operators) | error[no-word-operators]: Wizzy writes `and` as `&&`: the boolean operators are `&&`, `\|\|` and `!` | [line](../examples/site/idioms.wzi#no-word-operators) |
| [line](../crates/wizc/tests/programs/explain/nothing_these_programs_report_is_left_unexplained-38.wzi#no-increment) | error[no-increment]: Wizzy has no ++ operator | [line](../examples/site/idioms.wzi#no-increment) |
| [line](../crates/wizc/tests/programs/explain/nothing_these_programs_report_is_left_unexplained-40.wzi#no-semicolons) | error[no-semicolons]: Wizzy has no semicolons | End the statement with the line |
| [line](../crates/wizc/tests/programs/explain/nothing_these_programs_report_is_left_unexplained-41.wzi#no-block-comments) | error[no-block-comments]: Wizzy has no block comments: a comment is `//` to the end of the line | One `//` per line |
| [line](../crates/wizc/tests/programs/fixits/else_on_its_own_line.wzi#else-on-its-own-line) | error[else-on-its-own-line]: `else` continues the line its `}` is on: write `} else {` | [line](../examples/site/idioms.wzi#else-on-its-own-line) |
| [line](../crates/wizc/tests/programs/refusals/habits_from_other_languages_are_refused.wzi#no-user-traits) | error[no-user-traits]: Wizzy has no `impl` blocks: a `conform` block supplies an interface's functions, which stay ordinary functions | [line](../examples/site/idioms.wzi#method-syntax)<br>[line](../examples/site/idioms.wzi#no-user-traits) |
| [line](../crates/wizc/tests/programs/refusals/habits_from_other_languages_are_refused.wzi#no-pointers) | error[no-pointers]: Wizzy has no reference types: a parameter the function changes is written `name: inout T`, and every other value is passed as itself | [line](../examples/site/idioms.wzi#no-pointers) |
| [line](../crates/wizc/tests/programs/refusals/a_copy_is_not_an_alias.wzi#unknown-name) | error[unknown-name]: cannot find `null`. Wizzy has no null: an absent value is `None`, and a type that may be absent is `Option<T>` | [line](../examples/site/idioms.wzi#null) |
| [line](../crates/wizc/tests/programs/refusals/a_copy_is_not_an_alias.wzi#no-string-index) | error[no-string-index]: strings aren't bracket-indexable: iterate `chars()` or use `s.slice(range)` / `s.byte_slice(range)` | [line](../examples/site/idioms.wzi#no-string-index) |
| [line](../crates/wizc/tests/programs/refusals/a_let_binding_is_not_reassigned.wzi#immutable) | error[immutable]: `total` is immutable: declare it with `var` to mutate it | [line](../examples/site/idioms.wzi#immutable) |
| [line](../crates/wizc/tests/programs/refusals/a_copy_is_not_an_alias.wzi#immutable), in `for item in stock` | error[immutable]: `item` is immutable: declare it with `var` to mutate it. The binder is a copy, so `var` would change nothing | [line](../examples/site/idioms.wzi#immutable-binder) |
| [line](../crates/wizc/tests/programs/faucet/loop_labels-01.wzi#no-loop-labels) | error[no-loop-labels]: Wizzy has no loop labels: `break` and `continue` apply to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops | [line](../examples/site/idioms.wzi#no-loop-labels) |
| [line](../crates/wizc/tests/programs/resilience/a_rejected_named_function_keeps_its_scope-02.wzi#local-named-function), inside a body | error[local-named-function]: named functions are declared at module scope; a local function value uses `let name = fn(...) { ... }` | [line](../examples/site/idioms.wzi#local-named-function) |
| [line](../crates/wizc/tests/programs/refusals/a_function_without_uses_reaches_no_effect.wzi#missing-effect), calling `fs.exists` | error[missing-effect]: `cached` uses fs.read but its signature does not say so | [line](../examples/v0.2/effects.wzi#cached), or run `wzi fix` |
| [line](../crates/wizc/tests/programs/refusals/a_resource_is_closed_once.wzi#use-after-move), a second time | error[use-after-move]: this linear value was already moved | Lend it instead: [line](../examples/site/resources.wzi#record) |
| [line](../crates/wizc/tests/programs/core/overlapping_inout_places_are_refused.wzi#exclusivity) | error[exclusivity]: `xs` is passed inout twice with overlapping paths: two inout paths must be statically disjoint fields | [line](../examples/site/idioms.wzi#exclusivity) |
| [line](../crates/wizc/tests/programs/capabilities/an_authority_free_closure_carries_a_capability_it_cannot_use.wzi#capability-crossing), with `work: fn() -> Int` | error[capability-crossing]: this function value holds `caps`, a capability, but a function type with no `uses` holds none: delegate it first and hand over the value, as `let handed = delegate(caps)`, pass `caps` in as a parameter, or write the authority it is for into the type with `uses` | [line](../examples/site/idioms.wzi#capability-crossing) |
| [line](../crates/wizc/tests/programs/refusals/spawn_needs_a_scope.wzi#spawn-outside-scope) | error[spawn-outside-scope]: `spawn` needs an enclosing `scope` | [line](../examples/site/idioms.wzi#spawn-outside-scope) |
| [line](../crates/wizc/tests/programs/refusals/an_escaping_closure_cannot_write_its_capture.wzi#escaping-capture) | error[escaping-capture]: `n` is captured by value in an escaping closure | [line](../examples/site/idioms.wzi#escaping-capture) |

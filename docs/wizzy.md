# Writing Wizzy

This page teaches how to write correct, idiomatic Wizzy (`.wzi`) programs. Where it and
the [specification](spec/README.md) differ, the specification wins. Every program here
is a file the compiler's corpus runs, so each one checks and prints what is shown.

Write a change, then run these three commands from the project directory and repeat until
the last two pass:

```sh
wzi fmt
wzi check --deny-warnings
wzi test
```

`wzi fmt` rewrites files in place into the one canonical style: 90-column lines, and an
`if`/`else` whose branches fit on one line is written on one line. `wzi fmt --check`
changes nothing and prints the diff it would apply. A diagnostic names a code, such as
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
name. There are no references or pointers. A copy is shared until one side writes, so
passing a large struct or list costs a reference count, and a write copies what it changes.

[examples/site/intro.wzi](../examples/site/intro.wzi)

It prints:

[examples/site/expected/intro.stdout](../examples/site/expected/intro.stdout)

To change the caller's variable, declare the parameter `inout` and pass the place with `&`.
The argument must be a `var`, a field or index path into one (`&party.members[i]`), or
another `inout` parameter. In dot form the receiver needs no `&`: `xs.push(7)` is
`push(&xs, 7)`.

[examples/v0.1/inout.wzi](../examples/v0.1/inout.wzi)

A `read` parameter lends a resource for the call and leaves it with the caller.

`Int` is a 64-bit integer and `Float` a 64-bit float; `Int8` to `Int128`, `Uint8` to
`Uint128`, `Byte` and `Bool` complete the scalars. Numbers never mix implicitly: convert
with a call named after the type, `Float(n)` or `Uint8(n)`. Overflow, division by zero
and a failed conversion panic; a `checked_` form returns an `Option`. Integer division truncates toward
zero; `a.div_euclid(b)` and `a.rem_euclid(b)` divide `Int`s so the remainder is never negative
(`(-7).rem_euclid(2)` is `1`), and fail as `/` and `%` do. The operators are `+ - * / %`, the bitwise `& | ^ ~ << >>`, the comparisons, which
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
decimals, a width (`5`), `<`, `>` or `^` to align, `0` to zero-pad. A bare width
left-aligns text and right-aligns numbers. `{{` and `}}` are literal
braces. `"""` spans lines and `raw"..."` turns off escapes and holes. A `"""` value starts on
the line after the opener and ends with the line break before the closer, so a raw string holding
`"` always ends in a newline. There is no string
`+`: build text by interpolation and lists of parts with `join`.

[examples/v0.1/strings.wzi](../examples/v0.1/strings.wzi)

It prints:

[examples/v0.1/strings.stdout](../examples/v0.1/strings.stdout)

`len` counts characters and `byte_count` counts UTF-8 bytes; `chars()` gives the
characters as a list, `slice(range)` takes characters by position, and `contains`,
`starts_with`, `ends_with`, `split`, `lines`, `trim`, `trim_start`, `trim_end`, `replace`, `to_lower` and
`to_upper` do what they say. `is_alpha` and `is_space` hold for a non-empty string of Unicode
letters or of white space, as `is_ascii_alpha` and `is_ascii_space` do for ASCII. A string is not indexed with `[]`. `parse_int` and
`parse_float` return `Result<Int, ParseError>` and `Result<Float, ParseError>`, and
`parse_float32` a correctly rounded `Float32`.

[examples/site/everyday.wzi](../examples/site/everyday.wzi)

It prints:

[examples/site/expected/everyday.stdout](../examples/site/expected/everyday.stdout)

`for _ in` loops without naming the element, a `match` arm takes string literals, and
`(button.on_press)(21)` calls a function stored in a field: the parentheses pick the field
over a function named `on_press`.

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
tuples and `_`. An arm's value is an expression or a block, so an assignment needs braces:
`None => { total = 0 }`.

[examples/v0.1/pattern_matching.wzi](../examples/v0.1/pattern_matching.wzi#ticket_price,main)

`if let` (as in `first_word` above) and `while let Some(x) = next() { }` branch and loop
on one pattern. `if` is an expression when both branches are present, braces are always
required, and a condition takes no parentheses and must be a `Bool`.

Loops have one spelling each: `for pattern in iterable` over a list, set, deque, map
(`(key, value)` pairs in insertion order), `Bytes` or a range (`0..n` excludes `n`,
`0..=n` includes it, `(0..n).reversed()` counts down); `while condition`; and `loop` with
`break`. `break` and `continue` take no labels and no values; to leave nested loops,
put them in a function and `return`. Assigning to a `for` binder never changes the
collection: loop over `0..xs.len()` and write `xs[i]`. A `loop` with no `break` of its own
never completes, so it can end a function that leaves it only by `return`:

[crates/wizc/tests/programs/core/a_loop_with_no_break_of_its_own_never_completes.wzi](../crates/wizc/tests/programs/core/a_loop_with_no_break_of_its_own_never_completes.wzi#first_negative)

## Collections

`List<T>` is written `[1, 2]`, `Map<K, V>` is written `["ada": 36]`, and an empty one
needs its type: `Map<String, Int>()`, `List<Int>()` or an annotated `[]`. `Set<T>`,
`Deque<T>` and `Heap<T>` exist too. `xs[i]` panics out of
bounds and `xs.get(i)` returns an `Option`; `m[k]` is an `Option`, so a running count is
`m[k] = (m[k] ?? 0) + 1`. A key or set element must be `Hash`.

[examples/v0.1/collections.wzi](../examples/v0.1/collections.wzi)

It prints:

[examples/v0.1/collections.stdout](../examples/v0.1/collections.stdout)

`Arena<T>()` owns values that name one another by `Handle<T>`, so a structure with cycles,
parents or back edges needs no integer ids: `let h = a.insert(v)`, then `a[h]` reads and
writes like `xs[i]`, `a.remove(h)` moves the value out, and a removed handle is stale, so
`a.get(h)` is `None` and `a[h]` panics. `Graph<N, E>()` adds links: `add_node`, `connect`,
`outgoing`, `incoming`, `target`, `remove_node`, with `g[n]` and `g[l]`. Traverse with a
`List` as the stack. To save one, `json.write(g.snapshot())`; to load, parse a
`GraphSnapshot<N, E>` and call `restore()`, which answers `Err` for a malformed one.

[crates/wizc/tests/programs/graph/a_symbol_graph_holds_parent_and_back_edges.wzi](../crates/wizc/tests/programs/graph/a_symbol_graph_holds_parent_and_back_edges.wzi)

Lists also have `pop`, `remove`, `truncate`, `extend`, `contains`, `index_of`, `sort` and `sort_by_key` (in
place), `sorted`, `reversed`, `sum` (of a `List<Int>`), `min`, `max`, `count`, `any`, `all` and `concat`; maps
have `keys`, `values`, `contains_key`, `remove` and `insert_if_absent`. Tuples compare field by field, so a
tuple is a sort key with its ties broken in order: `sort_by_key(fn((word, count)) { (-count, word) })` sorts
by count, highest first, then by word.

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

`a ?? b` is `a`'s value or `b`, and `let x = found ?? return Err(e)` leaves early when there
is none; `a?.f()` calls through an `Option` and gives `None` when
`a` is `None`, and `unwrap`, `is_some`, `is_none`, `is_ok`, `is_err`, `map` and, on a
`Result`, `unwrap_or` complete the set:

[examples/v0.1/options.wzi](../examples/v0.1/options.wzi#User,display_name)

`main` may return `Result<(), E>`: an `Err` prints the error's `Show` text and a newline to
standard error, such as `Missing("x.txt")` for an enum, and exits with code 1. `env.args()`
holds the program's path first, then the arguments after `--`.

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
`net.connect`, `net.listen`, `process` to start programs, and `proc` for `exit`. A function's `uses` clause names exactly the
effects its body reaches, directly or through what it calls; a function with no clause
can exercise none. A private function's clause must match what the body does in both
directions; a `pub` function's clause is a ceiling and may reserve more. Effects are
sorted, and `uses fs` stands for every effect under `fs`.

[examples/v0.2/effects.wzi](../examples/v0.2/effects.wzi#score,cached,main)

You rarely write a clause: `wzi fix` writes and corrects them for the functions of the
root package. A function type's clause, its row, is written by hand:
`fn() -> Bool uses time`. The clause belongs to the nearest function type on its left, so
in `fn greeter() -> fn(String) uses io`, calling `greeter` exercises nothing and calling what it
returns exercises `io`. When the outer function has effects of its own, its clause comes
second: `fn greeter() -> fn(String) uses io uses fs.read`.

`wzi effects` prints under each function the line where each effect enters it. Waiting is
not an effect and no signature shows it, so the same command prints a `suspend:` line for a
function that can wait: on `join`, `send`, `receive` or a sleep, where a scope that started
a task ends, or through any function it calls. Calling a stored function value counts as
able to wait, because the function it holds is not known there. A function's first line can end
in `+ whatever step does`, for a function parameter it calls, or `+ whatever cleanup of T does`,
for a type parameter it may close. It can then wait whenever what the caller gives it can, and no
`suspend:` line says so.

## Capabilities and `main(caps: Caps)`

`main` takes nothing, or one `caps: Caps`, the root capability a permitted launch hands
it; no expression can construct one. The standard modules narrow it into values that
carry less, and a function handed one holds exactly that. `fs.read_only(caps, path)` and
`fs.read_write(caps, path)` return a `Result<fs.Dir, fs.Error>`, and a `Dir` takes the
`std.fs` operations with paths relative to it: `dir.read_text(name)`, `write_text`,
`read_bytes`, `write_bytes`, `exists` (a `Result<Bool, fs.Error>`), `list_dir`, `stat`,
`mkdir_all`, `remove_file`, `open_read` and `open_write`, each refused with
`fs.Error.Denied` outside it or beyond its grant. `stat` follows a link and describes what it leads
to: its `kind` is `fs.Kind.File`, `Dir` or `Other` (a pipe or a device), beside its `size`, which is 0 for a directory. `lstat`
describes the entry itself without following a link, and is the one call whose `kind` can be `Link`
(a symbolic link, or a Windows junction). `open_entry` opens the entry itself to read: a link is
refused where `open_read` follows it, and opening never waits on a pipe. `dir.canonical(path)` follows
every link along `path` and answers where it leads, as names below `dir` joined by `/` (`.` for `dir`
itself); a link that leads outside `dir` is `Denied`, never an outside path. `canonical_entry` resolves
the directory part the same way and keeps the last name as written, unfollowed, so it may name a link
or a file that does not exist yet. `fs.canonical(path)` and `fs.canonical_entry(path)` take no `Dir`
and answer an absolute host path; on Windows it is an ordinary `C:\` path where that form names the
same file, and keeps its `\\?\` prefix otherwise. `fs.stat(file)` describes an
open `File`, so what a program checks is what it reads; its `read_only` says whether its permissions
refuse a write. `dir.replace(name, bytes, seen)` publishes a whole file so a reader sees the old
file or the new one. Pass `None` to create a new file exclusively or the last `lstat` of a regular
file to replace it. A failed comparison returns `fs.Error.Changed`. The host checks metadata just
before renaming. Writers that need to exclude one another must coordinate across those two steps.
`fs.Error.Unsynced` means the change was made but durability was not confirmed.
`mkdir` makes exactly one directory and is refused when the name is taken.
`remove_dir` removes an empty directory. `env.vars(caps)`, `time.clock(caps)`,
`random.source(caps)`, `io.console(caps)`, `process.runner(caps)`, `net.host(caps, name)`
and `secrets.source(caps)` narrow the others. A capability enters a spawned task only as
`delegate(value)`, which the task opens with `receive`.

[examples/v0.3/capabilities.wzi](../examples/v0.3/capabilities.wzi)

`wzi run examples/v0.3/capabilities.wzi --allow fs --allow io` prints:

[examples/v0.3/capabilities.stdout](../examples/v0.3/capabilities.stdout)

A relative path, in `fs.read_only(caps, "data")` or in `--allow fs.read:data`, resolves from the
directory `wzi run` is started in, not from the program's file.

A closure stored in a function type with no `uses` may not capture a capability. Pass the
capability in as a parameter, type the function with the `uses` it needs, or delegate it
first and store the `Delegated` value. The ambient forms such as `fs.read_text(path)`
still work in a program that takes no `Caps`; narrowing protects what a collaborator can
reach, and it is not a sandbox.

## Resources and cleanup

A `resource` is a struct the world holds once: a file, a socket, a notebook. Using it by
value moves it, and a later use is `use-after-move`. Lend it with `inout` (`&notebook`) or
to a `read` parameter. Its module declares exactly one `fn close(r: T)`, which takes the
value apart with its constructor pattern. A function that takes a resource `inout`
declares the effects of its `close`: if that function panics it never writes the value
back, so it closes the value itself.

[examples/site/resources.wzi](../examples/site/resources.wzi)

It prints:

[examples/site/expected/resources.stdout](../examples/site/expected/resources.stdout)

A named binding holds its value until its block ends, and a by-value parameter until its
function returns; a `read` or `inout` parameter is the caller's. Whatever is still live then is
cleaned up newest first, which for a resource is an implicit `close`. The same cleanup runs on
every exit: `return`, a failing `try`, `break`, `continue`, a panic or cancellation.
`let _ = value` cleans a value up on the spot. A temporary goes with what consumes it: passed to
a function, it is released when that call returns; iterated by `for`, when the loop ends. Within
one value the last part goes first: the last field of a struct, the last element of a list. A
resource taken apart with its constructor pattern is finished, so no `close` follows.

[examples/site/cleanup.wzi](../examples/site/cleanup.wzi)

It prints:

[examples/site/expected/cleanup.stdout](../examples/site/expected/cleanup.stdout)

Hover, and `wzi query hover`, say of a name that holds a resource who closes it and when. They
say nothing of a name inside a closure, a `spawn` or a `supervise` body, or of a value whose type
parameter or task leaves the answer open.

`fs.File`, `net.Socket`, `net.Listener`, `process.Child` and `process.Pipe` are resources;
`fs.read_text` and `fs.write_text` open and close in one call.

## Tasks: `scope`, `spawn`, channels and `supervise`

`spawn expr` starts `expr` on a new green task and returns a `Task<T>`; `task.join()`
waits for its value. `spawn` is legal only inside a `scope` in the same function, and
leaving the scope waits for every task it started, joined or not, before the next statement
runs. There is no `async` or `await`: any function may wait, and nothing is marked.

[examples/site/concurrency.wzi](../examples/site/concurrency.wzi)

It prints `[36, 49]`. A task captures copies of what it uses and moves in the resources it
uses, so it never shares mutable state with its parent. The first child to panic cancels
its siblings and the panic leaves the `scope`; an `Err` a task returns is just its value.
Tasks talk through a `Channel<T>` from `channel(capacity)`: `send`, `receive` (an `Option`,
`None` once closed and drained) and `close`. Capacity 0 is a rendezvous. Sending on a closed
channel panics, so the producer closes the channel after its last `send`, and the consumer
reads with `while let` until `None`:

[examples/site/channel.wzi](../examples/site/channel.wzi)

It prints `[3, 2, 1]`.

The scope's owner stops a task it no longer needs with `t.cancel()`. The task unwinds at its
next checkpoint, cleaning up as on any exit, and the scope swallows the cancellation; nothing
can catch it. Loops pass checkpoints too, so even `loop {}` is stopped. A `Task` is never copied and never enters another task, so its owner joins it or
cancels it, once. `close` belongs to the sender, and a send on a closed channel panics: a
consumer that has read enough cancels the producer instead. A timeout races the work against a
`time.sleep_ms` timer in one channel and cancels both.

[examples/v0.2/cancellation.wzi](../examples/v0.2/cancellation.wzi#sum_first,answer_within)

`supervise { body }` runs the body as its own task and is a `Result<T, Fault>`: a panic in
the body comes back as `Err(fault)` after the body has cleaned up, and the rest of the
program goes on. `fault.message()` describes it. A body that gives no value, such as one that
ends in `panic`, fixes no `T`: annotate the binding, `let r: Result<(), Fault> = supervise { }`.

[crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.wzi](../crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.wzi)

It prints:

[crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.stdout](../crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.stdout)

**Share state through a task that owns it and a channel.** At M6, actors take over that job
([chapter 16](spec/16-actors.md)), and `actor` is a reserved word until then. An
actor is written `actor Name { fields and functions }`: `Name(...)` builds one and returns a
handle, and `handle.f(args)` waits in line while the actor serves one call at a time to its end. Fields are named bare inside the actor and nowhere else; arguments and results
are `Transfer`, so no handle passes through an actor's function. The actor's fields are cleaned
up where its last handle is released, and a crash in a call raises at the caller unless the call
is inside `supervise`.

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
filename. Items are private unless marked `pub`. Values, functions and modules are
`snake_case`, each `_`-separated word starting with a letter (`pio2_1` is refused), and types and
variants `UpperCamel`. A module-level `let` is a constant, evaluated before anything runs: literals,
other constants, constructors, arithmetic and collections of those, and no function call
(`const-expr`). `import geometry` binds the module
`geometry`, `import geometry.Rect` binds one `pub` type, and `as` picks another name. The
standard library is always `std.`: `import std.fs` binds `fs`. There are no glob or
selective imports.

[crates/wizc/tests/programs/projects/shapes/src/geometry.wzi](../crates/wizc/tests/programs/projects/shapes/src/geometry.wzi)

[crates/wizc/tests/programs/projects/shapes/src/main.wzi](../crates/wizc/tests/programs/projects/shapes/src/main.wzi)

[crates/wizc/tests/programs/projects/shapes/tests/geometry_test.wzi](../crates/wizc/tests/programs/projects/shapes/tests/geometry_test.wzi)

`room.area()` reaches `geometry.area` because `geometry` declares `Rect`. The package file
names the package, its language `level` (absent, the first level, `2026`) and the oldest
`toolchain` that builds it; a toolchain that cannot read the level or is older refuses before
anything compiles. `wzi new` writes both keys. `wzi add name` adds a dependency and pins it in
`wzi.lock`, and `import name.module` uses one:

[crates/wizc/tests/programs/levels/2026/pinned/wzi.toml](../crates/wizc/tests/programs/levels/2026/pinned/wzi.toml)

## The standard library

The prelude needs no import. A host module is imported as `import std.name`, and a
function that calls it declares the module's effect. `io.read_line()` gives `Ok(Some(line))`
for the next line of standard input without its line break, `Ok(None)` at the end and
`Err(Utf8Error)` for a line that is not UTF-8, so `while let` over `try` reads it all:

[crates/wizc/tests/programs/stdio/words_are_read_until_input_ends.wzi](../crates/wizc/tests/programs/stdio/words_are_read_until_input_ends.wzi)

Given `the cat`, `sat on the mat` and `the end` on standard input, it prints:

[crates/wizc/tests/programs/stdio/words_are_read_until_input_ends.stdout](../crates/wizc/tests/programs/stdio/words_are_read_until_input_ends.stdout)

| Module | What it holds | Effect |
| --- | --- | --- |
| prelude | `print`, `panic`, `exit`, `List` and `Bytes` (`push`, `pop`, `truncate`, `extend` and more), `Map`, `Set`, `Deque`, `Heap`, `Arena`, `Graph`, `Option`, `Result`, string and number functions, `channel`, `delegate`, `receive` | `io` for `print`, `proc` for `exit`, otherwise none |
| `std.io` | `io.print(console, text)`, `eprint`, `read_line` (`Ok(None)` at the end, `Err(Utf8Error)` for a line that is not UTF-8), `is_terminal(stream)` for an `io.Stream`, `console(caps)` | `io` |
| `std.fs` | `read_text`, `write_text`, `read_bytes`, `write_bytes`, `exists`, `list_dir`, `stat` and `lstat` (a `Metadata` with a `Kind`), `canonical` and `canonical_entry`, `read_only` and `read_write` (a `Dir`), `open_read`, `open_entry` and the `File` resource | `fs.read`, `fs.write` |
| `std.env` | `args()`, `var(name)`, `vars(caps)`, `executable()` (the running executable's path) | `env` |
| `std.time` | `now_ms`, `monotonic_ms`, `sleep_ms`, `clock(caps)` | `time` |
| `std.random` | `int(low, high)`, `float()`, `source(caps)`; `wzi run --seed n` replays | `random` |
| `std.secrets` | `token`, `bytes`, `int` (a `Secret`), `wrap`, `equal`, `expose` | `secrets` for minting |
| `std.net` | `host(caps, name)`, `connect`, `listen`, `accept`, `read`, `write` | `net.connect`, `net.listen` |
| `std.process` | `runner(caps)`, `spawn`, `wait` and the `Child` and `Pipe` resources | `process` |
| `std.json` | `json.parse(text)` as a `Result<T, json.Error>`, `json.write(value)`; a field's `as "key"` names its JSON key, and a field that is `None` is left out | none |
| `std.http` | `serve`, `send`, `get`, `post_text`, `endpoint` over `std.net` | its `net` effects |
| `std.math` | `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `ln`, `log10`, `pow`, `floor`, `ceil`, `round` (a tie away from zero), `trunc`, `pi`, `e`, with `checked_` forms; `infinity`, `nan` and `is_nan`, `is_infinite`, `is_finite` for raw floats | none |
| `std.crypto`, `std.date`, `std.num`, `std.bytes`, `std.unicode` | SHA-256, SHA-512, HMAC-SHA256 and Ed25519 signing and verification, UTC calendar arithmetic, wrapping and saturating arithmetic, endian reads and writes, display width | none |

The [prelude inventory](spec/prelude-inventory.md) lists every signature of the prelude and of
the modules the compiler provides, with its effect. `std.crypto`, `std.date`, `std.http`,
`std.json`, `std.math` and `std.unicode` are written in Wizzy and are not in it.

`http.serve(caps, listener, handler)` delegates the root to each connection task. The
handler may read files or call another service, and its effects enter the caller's row.
The two-argument form accepts an authority-free handler. Both forms run the handler under
`supervise`, so a panic answers 500 on its own connection and the service keeps serving.
To send a header such as the preview token below, put it in the `headers` list of an
`http.Request`. Call `http.send(endpoint, request)` for the status, headers and body.
A redirect comes back to you before another request can carry the token elsewhere.

This service narrows its root into a listener and a secrets source:

[examples/v0.3/http_service.wzi](../examples/v0.3/http_service.wzi)

Started with the command in its header, it prints `listening on :8080` and the preview token.
`GET /greet?name=Ada%20L` answers 200 with `content-type: application/json` and the body
`{"name":"Ada L","message":"Hello, Ada L!"}`, `/health` answers `up`, an unknown path 404, and
`/preview` 401 unless the request's `x-preview-token` header carries the printed token.
`/readme` reads `README.md`, and `/upstream` calls this service's `/health` route over HTTP.

## The command line

| Command | What it does |
| --- | --- |
| `wzi new <name>` | Make a project directory with `wzi.toml`, `src/`, `tests/` and agent instructions |
| `wzi run [file] [-- args]` | Run `main`. `--allow <effect>` (such as `fs.read`, `fs`, `fs.read:/tmp`, `net.connect:host:443`) and `--deny-all` grant less than the program declares, and the launch is refused before `main` if that is not enough; a native binding `main` reaches runs under them only with `--allow native:<module>.<binding>`, and only such a binding's library is loaded; `--seed <n>` fixes `std.random` |
| `wzi check [file]` | Parse, resolve and type-check; `--deny-warnings` fails on warnings, `--format json` gives data |
| `wzi test [file]` | Run the test blocks; `--filter <text>`, `--json`, `--schedules N`, and `run`'s authority flags |
| `wzi fmt [path]` | Rewrite files in place into the canonical style; `--check` prints the diff instead |
| `wzi fix [file]` | Apply the compiler's machine fixes, above all `uses` clauses, to the root package; `--check` only reports; `--to <level>` migrates the root package to the next language level |
| `wzi capabilities [file]` | Report the authority of running the program, calling its public API and running its tests |
| `wzi interface [file]` | Print every `pub` item with its signature and `uses` ceiling |
| `wzi explain <code>` | Print the long explanation of a diagnostic code |
| `wzi query <question>` | Ask about saved source and receive JSON. Use `--help` for position queries such as `members` and `fits`. |
| `wzi levels` | List the language levels this toolchain reads, the current one first |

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
| [line](../crates/wizc/tests/programs/refusals/a_resource_is_closed_once.wzi#use-after-move), a second time | error[use-after-move]: this linear value was already moved | Lend it instead: [line](../examples/site/resources.wzi#write) |
| [line](../crates/wizc/tests/programs/core/overlapping_inout_places_are_refused.wzi#exclusivity) | error[exclusivity]: `xs` is passed inout twice with overlapping paths: two inout paths must be statically disjoint fields | [line](../examples/site/idioms.wzi#exclusivity) |
| [line](../crates/wizc/tests/programs/capabilities/an_authority_free_closure_carries_a_capability_it_cannot_use.wzi#capability-crossing), with `work: fn() -> Int` | error[capability-crossing]: this function value holds `caps`, a capability, but a function type with no `uses` holds none: delegate it first and hand over the value, as `let handed = delegate(caps)`, pass `caps` in as a parameter, or write the authority it is for into the type with `uses` | [line](../examples/site/idioms.wzi#capability-crossing) |
| [line](../crates/wizc/tests/programs/refusals/spawn_needs_a_scope.wzi#spawn-outside-scope) | error[spawn-outside-scope]: `spawn` needs an enclosing `scope` | [line](../examples/site/idioms.wzi#spawn-outside-scope) |
| [line](../crates/wizc/tests/programs/refusals/an_escaping_closure_cannot_write_its_capture.wzi#escaping-capture) | error[escaping-capture]: `n` is captured by value in an escaping closure | [line](../examples/site/idioms.wzi#escaping-capture) |
| [line](../crates/wizc/tests/programs/refusals/a_variant_does_not_take_a_conversion_name.wzi#reserved-variant-name), a variant | error[reserved-variant-name]: variant `TokenKind.Int` would take `Int(...)` from the built-in `Int` | Any name that is not a conversion, such as `Number(String)` |

Other habits compile and mean something else here:

| Code | What it does |
| --- | --- |
| `let _ = file` | Closes the file now. Name the binding to hold it to the end of the block |
| `let pair = Pair(first: a, second: b)`, or `[a, b]` | At the end of the block closes `b`, then `a` |
| `match file { File(name) => ... }` | Ends the resource. Its `close` does not run as well |
| `fn stamp(parcel: inout Parcel) uses io` | Closes the parcel if it panics, which is why it needs the effects of `close`. The caller gets the parcel back only when the call returns |
| `fn upload(file: File) uses io` | Takes the file and closes it when it returns. Write `read File` to look without taking |
| `panic("bad")` with files open | Closes them on the way out, and cancels the sibling tasks, which close theirs |
| `loop {}` in a task | Is still cancelled when a sibling panics or its owner cancels it |
| `scope { let _ = spawn work() }` | Waits for `work` at the closing brace |
| `jobs.send(1)` | Needs no effect. Sending a resource needs the effects of its `close`, which runs if the send fails |

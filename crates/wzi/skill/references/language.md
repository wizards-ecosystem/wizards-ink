<!-- Generated from docs/wizzy.md by scripts/generate_agent_reference.mjs; do not edit. -->

This copy tracks the repository head; `wzi --version` names its toolchain.

Sections, by the line of this file each starts on:

- 47: A complete program
- 149: Bindings and values
- 255: Functions and uniform call syntax
- 278: Text and interpolation
- 445: Structs, enums and `match`
- 550: Collections
- 673: Errors: `Result`, `Option` and `try`
- 733: Closures
- 762: Interfaces and generics
- 820: Effects and `uses`
- 870: Capabilities and `main(caps: Caps)`
- 980: Resources and cleanup
- 1103: Tasks: `scope`, `spawn`, channels and `supervise`
- 1262: Tests
- 1303: Modules and packages
- 1364: The standard library
- 1559: The command line
- 1575: Habits from other languages

# Writing Wizzy

This page teaches how to write correct, idiomatic Wizzy (`.wzi`) programs. Where it and
the [specification](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/spec/README.md) differ, the specification wins. Every program here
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

```wzi title="examples/site/stock.wzi"
import std.env
import std.fs

struct Order {
    item: String
    count: Int
}

enum StockError {
    Unreadable(String)
    BadOrder(String)
}

conform fs.Error to ConvertsTo<StockError> {
    fn convert(error: fs.Error) -> StockError {
        StockError.Unreadable("{error}")
    }
}

fn parse_order(entry: String) -> Result<Order, StockError> {
    let words = entry.trim().split(" ")
    if words.len() != 2 {
        return Err(StockError.BadOrder(entry.trim()))
    }
    match words[1].parse_int() {
        Ok(count) => Ok(Order(item: words[0], count))
        Err(_) => Err(StockError.BadOrder(entry.trim()))
    }
}

fn load(path: String) -> Result<List<String>, StockError> uses fs.read {
    let text = try fs.read_text(path)
    Ok(text.split(","))
}

fn parse_all(entries: List<String>) -> List<Result<Order, StockError>> {
    scope {
        var tasks: List<Task<Result<Order, StockError>>> = []
        for entry in entries {
            tasks.push(spawn parse_order(entry))
        }
        var parsed: List<Result<Order, StockError>> = []
        for task in tasks {
            parsed.push(task.join())
        }
        parsed
    }
}

fn tally(orders: List<Order>) -> Map<String, Int> {
    var totals = Map<String, Int>()
    for order in orders {
        totals[order.item] = (totals[order.item] ?? 0) + order.count
    }
    totals
}

fn main() -> Result<(), StockError> uses env, fs.read, io {
    let path = env.args().get(1) ?? "examples/site/stock.txt"
    var orders: List<Order> = []
    for parsed in parse_all(try load(path)) {
        match parsed {
            Ok(order) => orders.push(order)
            Err(StockError.BadOrder(entry)) => print("skipped `{entry}`")
            Err(error) => return Err(error)
        }
    }
    for (item, count) in tally(orders) {
        print("{item:<6}{count:3}")
    }
    Ok(())
}

test "an order is an item and a count" {
    assert parse_order(" fig 5") == Ok(Order(item: "fig", count: 5))
    assert parse_order("plum lots").is_err()
}

test "a tally adds the counts of one item" {
    let totals = tally([Order(item: "pear", count: 2), Order(item: "pear", count: 3)])
    assert (totals["pear"] ?? 0) == 5
}
```

From the repository root, `wzi run examples/site/stock.wzi` reads
`examples/site/stock.txt` (`pear 2, fig 5, pear 3, plum lots, fig 1`) and prints:

```text title="examples/site/expected/stock.stdout"
skipped `plum lots`
pear    5
fig     6
```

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

```wzi title="examples/site/intro.wzi"
struct Service {
    name: String
    ports: List<Int>
}

fn exposed(service: Service, port: Int) -> Service {
    var next = service
    next.ports.push(port)
    next
}

fn main() uses io {
    let private = Service(name: "ledger", ports: [7000])
    let public = exposed(private, 443)
    print("private: {private.ports}")
    print("public: {public.ports}")
}

test "changing a value leaves the original alone" {
    let first = Service(name: "api", ports: [8080])
    let second = exposed(first, 8443)
    assert first.ports == [8080]
    assert second.ports == [8080, 8443]
}
```

It prints:

```text title="examples/site/expected/intro.stdout"
private: [7000]
public: [7000, 443]
```

To change the caller's variable, declare the parameter `inout` and pass the place with `&`.
The argument must be a `var`, a field or index path into one (`&party.members[i]`), or
another `inout` parameter. In dot form the receiver needs no `&`: `xs.push(7)` is
`push(&xs, 7)`.

```wzi title="examples/v0.1/inout.wzi"
// inout: a function that mutates its caller's variable: explicit at both ends.

fn insertion_sort(list: inout List<Int>) {
    // Insertion sort, in place
    var i = 1
    while i < list.len() {
        var j = i
        while j > 0 && list[j - 1] > list[j] {
            let tmp = list[j]
            list[j] = list[j - 1]
            list[j - 1] = tmp
            j -= 1
        }
        i += 1
    }
}

fn add_bonus(score: inout Int, bonus: Int) {
    score += bonus
}

fn main() uses io {
    var scores = [42, 7, 99, 13, 58]

    insertion_sort(&scores) // the & says: this call mutates scores
    print("sorted: {scores}")

    var total = 90
    add_bonus(&total, 10)
    print("total: {total}") // 100
}

test "sort works in place" {
    var xs = [3, 1, 2]
    insertion_sort(&xs)
    assert xs == [1, 2, 3]
}
```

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

```wzi title="examples/site/idioms.wzi"
fn norm(p: Point) -> Int {
    p.x * p.x + p.y * p.y
}
```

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

```wzi title="examples/v0.1/strings.wzi"
// Strings: always-on {} interpolation, format specs, escapes, core methods.

fn main() uses io {
    let name = "Wizzy"
    let price = 19.994
    let qty = 3

    // Interpolation works in every string: no prefix to forget
    print("Hello {name}, that's {qty} items at {price:.2} each")

    // Format specs: width, alignment, zero-padding
    print("{name:<10}|") // left-aligned in 10 columns
    print("{qty:5}|") // right-aligned in 5 columns
    print("{qty:03}|") // 003

    // Literal braces
    print("set: {{1, 2, 3}}")

    // Expressions in holes
    print("total: {price * Float(qty):.2}")

    // Core methods
    let raw = "  The Quick, Brown Fox  "
    let clean = raw.trim().to_lower()
    print(clean)
    print("words: {clean.split(", ").len()}")
    assert clean.starts_with("the")
    assert clean.contains("fox")

    // Parsing is fallible, so it returns Result
    match "42".parse_int() {
        Ok(n) => print("parsed {n}")
        Err(_) => print("not a number")
    }

    // There is no string + : combining uses interpolation, accumulating uses join
    var parts: List<String> = []
    for i in 1..=3 {
        parts.push("item {i}")
    }
    print(parts.join(" | ")) // item 1 | item 2 | item 3
}
```

It prints:

```text title="examples/v0.1/strings.stdout"
Hello Wizzy, that's 3 items at 19.99 each
Wizzy     |
    3|
003|
set: {1, 2, 3}
total: 59.98
the quick, brown fox
words: 2
parsed 42
item 1 | item 2 | item 3
```

`len` counts characters and `byte_count` counts UTF-8 bytes; `chars()` gives the
characters as a list, `slice(range)` takes characters by position, and `contains`,
`starts_with`, `ends_with`, `split`, `lines`, `trim`, `trim_start`, `trim_end`, `replace`, `to_lower` and
`to_upper` do what they say. `is_alpha` and `is_space` hold for a non-empty string of Unicode
letters or of white space, as `is_ascii_alpha` and `is_ascii_space` do for ASCII. A string is not indexed with `[]`. `parse_int` and
`parse_float` return `Result<Int, ParseError>` and `Result<Float, ParseError>`, and
`parse_float32` a correctly rounded `Float32`.

```wzi title="examples/site/everyday.wzi"
// Everyday forms: alignment, text queries, sorting, patterns, updates and function fields.
struct Chore {
    name: String
    done: Bool
}

struct Button {
    label: String
    on_press: fn(Int) -> Int
}

fn columns(name: String, count: Int) -> String {
    "[{name:6}][{count:6}][{name:>6}][{count:<6}]"
}

fn kind(word: String) -> String {
    match word {
        "yes" | "y" => "agree"
        "no" => "refuse"
        _ => if word.ends_with("?") { "ask" } else { "other" }
    }
}

fn letters(word: String) -> Int {
    var count = 0
    for _ in word.chars() {
        count += 1
    }
    count
}

fn first_word(text: String) -> String {
    if let Some(word) = text.split(" ").get(0) { word } else { "" }
}

fn finish(chore: Chore) -> Chore {
    Chore(..chore, done: true)
}

fn main() uses io {
    print(columns("fig", 42))
    for word in ["yes", "no", "why?", "ok"] {
        print("{word}: {kind(word)}")
    }
    print("{letters("héllo")} letters, contains ll: {"héllo".contains("ll")}")
    let ages = ["grace": 45, "ada": 36]
    print("{ages.keys().sorted()}")
    var scores = [3, 1, 2]
    scores.sort()
    print("{scores}")
    match "2.5x".parse_float() {
        Ok(x) => print("{x}")
        Err(error) => print("not a number: {error}")
    }
    let chore = finish(Chore(name: "write", done: false))
    print("{chore.name} done: {chore.done}")
    let button = Button(label: "double", on_press: fn(n: Int) -> Int { n * 2 })
    print("{button.label}: {(button.on_press)(21)}")
    print(first_word("hello wizzy"))
}

test "a word is counted by its characters" {
    assert letters("héllo") == 5
    assert kind("why?") == "ask"
}
```

It prints:

```text title="examples/site/expected/everyday.stdout"
[fig   ][    42][   fig][42    ]
yes: agree
no: refuse
why?: ask
ok: other
5 letters, contains ll: true
["ada", "grace"]
[1, 2, 3]
not a number: Invalid("2.5x")
write done: true
double: 42
hello
```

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

```wzi title="examples/v0.1/enums.wzi"
// Enums (sum types) with payloads, exhaustive matching.

enum Shape {
    Circle(Float)
    Rect(Float, Float)
    Empty
}

fn area(s: Shape) -> Float {
    match s {
        Circle(r) => 3.14159265 * r * r
        Rect(w, h) => w * h
        Empty => 0.0
    }
}

fn describe(s: Shape) -> String {
    // Qualified variant patterns always work too
    match s {
        Shape.Circle(r) => "circle of radius {r}"
        Shape.Rect(w, h) => "{w} x {h} rectangle"
        Shape.Empty => "nothing"
    }
}

fn main() uses io {
    let shapes = [Shape.Circle(2.0), Shape.Rect(3.0, 4.0), Shape.Empty]

    for s in shapes {
        print("{describe(s)} has area {area(s):.2}")
    }
}

test "areas" {
    assert area(Shape.Rect(3.0, 4.0)) == 12.0
    assert area(Shape.Empty) == 0.0
}
```

`match` is an expression and must cover every case; a missing case is a compile error
that names one. Arms are separated by newlines and take literals, ranges (`0..=4`),
alternatives (`6 | 7`), guards (`x if x >= 65`), struct patterns with `..` for the rest,
tuples and `_`. An arm's value is an expression or a block, so an assignment needs braces:
`None => { total = 0 }`.

```wzi title="examples/v0.1/pattern_matching.wzi"
fn ticket_price(age: Int) -> Int {
    match age {
        0..=4 => 0
        5..=17 => 8
        x if x >= 65 => 6
        _ => 12
    }
}

fn main() uses io {
    let u = User(id: 7, name: "Ada", age: 36)

    // Struct destructuring in a match
    match u {
        User(name, age, ..) => print("{name} pays {ticket_price(age)}")
    }

    // Destructuring in a let
    let (low, high) = (1, 7)
    for day in low..=high {
        print("day {day}: {greeting(day)}")
    }
}
```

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

```wzi title="crates/wizc/tests/programs/core/a_loop_with_no_break_of_its_own_never_completes.wzi"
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

## Collections

`List<T>` is written `[1, 2]`, `Map<K, V>` is written `["ada": 36]`, and an empty one
needs its type: `Map<String, Int>()`, `List<Int>()` or an annotated `[]`. `Set<T>`,
`Deque<T>` and `Heap<T>` exist too. `xs[i]` panics out of
bounds and `xs.get(i)` returns an `Option`; `m[k]` is an `Option`, so a running count is
`m[k] = (m[k] ?? 0) + 1`. A key or set element must be `Hash`.

```wzi title="examples/v0.1/collections.wzi"
// Lists and maps: literals, iteration, map/filter, Option-returning lookups.

fn main() uses io {
    // Lists
    var scores = [82, 91, 68, 100, 55]
    scores.push(74)

    let high = scores.filter(fn(s) { s >= 80 })
    let curved = scores.map(fn(s) { min(s + 5, 100) })

    print("count: {scores.len()}")
    print("high scorers: {high}")
    print("curved: {curved}")

    // Safe indexing returns Option
    match scores.get(99) {
        Some(s) => print("99th score: {s}")
        None => print("no 99th score")
    }

    // Maps
    var ages = ["ada": 36, "grace": 45]
    ages["alan"] = 41

    for (name, age) in ages {
        print("{name} is {age}")
    }

    // Lookup is an Option: ?? supplies the default
    let ada = ages["ada"] ?? 0
    print("ada: {ada}")
}
```

It prints:

```text title="examples/v0.1/collections.stdout"
count: 6
high scorers: [82, 91, 100]
curved: [87, 96, 73, 100, 60, 79]
no 99th score
ada is 36
grace is 45
alan is 41
ada: 36
```

`Arena<T>()` owns values that name one another by `Handle<T>`, so a structure with cycles,
parents or back edges needs no integer ids: `let h = a.insert(v)`, then `a[h]` reads and
writes like `xs[i]`, `a.remove(h)` moves the value out, and a removed handle is stale, so
`a.get(h)` is `None` and `a[h]` panics. `Graph<N, E>()` adds links: `add_node`, `connect`,
`outgoing`, `incoming`, `target`, `remove_node`, with `g[n]` and `g[l]`. Traverse with a
`List` as the stack. To save one, `json.write(g.snapshot())`; to load, parse a
`GraphSnapshot<N, E>` and call `restore()`, which answers `Err` for a malformed one.

```wzi title="crates/wizc/tests/programs/graph/a_symbol_graph_holds_parent_and_back_edges.wzi"
struct Symbol {
    name: String
    parent: Handle<Symbol>?
    callers: List<Handle<Symbol>>
}

fn record_call(
    symbols: inout Arena<Symbol>,
    caller: Handle<Symbol>,
    callee: Handle<Symbol>,
) {
    symbols[callee].callers.push(caller)
}

fn rename(symbol: inout Symbol, name: String) {
    symbol.name = name
}

fn qualified(symbols: Arena<Symbol>, at: Handle<Symbol>) -> String {
    var parts = List<String>()
    var cursor = Some(at)
    while let Some(here) = cursor {
        parts.push(symbols[here].name)
        cursor = symbols[here].parent
    }
    parts.reversed().join(".")
}

fn main() uses io {
    var symbols = Arena<Symbol>(tag: 1)
    let module = symbols.insert(Symbol(name: "main", parent: None, callers: []))
    let f = symbols.insert(Symbol(name: "f", parent: Some(module), callers: []))
    let helper = symbols.insert(Symbol(name: "helper", parent: Some(f), callers: []))
    record_call(&symbols, f, f)
    record_call(&symbols, helper, f)
    record_call(&symbols, f, helper)
    print("{symbols[f].name} has {symbols[f].callers.len()} callers")
    symbols[module].callers.push(f)
    rename(&symbols[f], "g")
    print(
        "{symbols[f].name} {symbols[module].callers.len()} {qualified(symbols, helper)}",
    )
    for (at, symbol) in symbols {
        var names = List<String>()
        for caller in symbol.callers {
            names.push(symbols[caller].name)
        }
        print("{at} {symbol.name} <- {names}")
    }
}
```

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

```wzi title="examples/v0.1/errors.wzi"
fn parse_port(text: String) -> Result<Int, ConfigError> {
    match text.parse_int() {
        Ok(p) => {
            if p > 0 && p < 65536 { Ok(p) } else { Err(ConfigError.BadPort(text)) }
        }
        Err(_) => Err(ConfigError.BadPort(text))
    }
}

fn parse_config(text: String) -> Result<Config, ConfigError> {
    let lines = text.lines()
    if lines.len() < 2 {
        return Err(ConfigError.Empty)
    }

    // `try`: unwrap the Ok, or return the Err to OUR caller right now.
    let host = lines.get(0).unwrap()
    let port = try parse_port(lines.get(1).unwrap())

    Ok(Config(host: host, port: port))
}
```

`a ?? b` is `a`'s value or `b`, and `let x = found ?? return Err(e)` leaves early when there
is none; `a?.f()` calls through an `Option` and gives `None` when
`a` is `None`, and `unwrap`, `is_some`, `is_none`, `is_ok`, `is_err`, `map` and, on a
`Result`, `unwrap_or` complete the set:

```wzi title="examples/v0.1/options.wzi"
struct User {
    name: String
    nickname: String?
}

fn display_name(u: User) -> String {
    match u.nickname {
        Some(nick) => nick
        None => u.name
    }
}
```

`main` may return `Result<(), E>`: an `Err` prints the error's `Show` text and a newline to
standard error, such as `Missing("x.txt")` for an enum, and exits with code 1. `env.args()`
holds the program's path first, then the arguments after `--`.

## Closures

`fn(x) { body }` is a closure, and its parameter types are inferred when the context
fixes them. A function type is written `fn(Int) -> Int`. A closure passed to a parameter
that only calls it may change the caller's `var`s; a closure that is stored, returned or
run on a task captures copies and may not assign to them (`escaping-capture`). For state
that lives on, take and return the value: `fn(state: State, event: Event) -> State`.

```wzi title="examples/v0.2/effects.wzi"
// Higher-order functions are effect-polymorphic implicitly: `retry` has
// whatever effects `attempt` has, plus its own `time`. Nothing extra is written,
// and its bare-looking `fn() -> Bool` parameter is polymorphic, not pure.
fn retry(times: Int, attempt: fn() -> Bool) -> Bool uses time {
    var left = times
    while left > 1 {
        if attempt() {
            return true
        }
        time.sleep_ms(1)
        left -= 1
    }
    attempt()
}
```

A parameter of a bare function type forwards whatever its argument does, so `retry` needs
only its own `time`. In a field, a result or a list element, a bare `fn` type means "does
nothing with authority"; a stored function that prints is typed `fn() uses io`.

## Interfaces and generics

A type parameter `<T>` admits copyable types; `<resource T>` admits resources too. A bound
asks for a derived trait, `Show` (interpolation), `Eq`, `Ord`, `Hash` or `Transfer`
(crossing to a task), joined with `+`. Nobody implements these: the compiler derives
them from the type's parts. `Copy` is never written.

```wzi title="examples/v0.2/traits.wzi"
// This implementation replaces and returns candidates, so it also asks for `Copy`.
fn largest<T: Ord>(xs: List<T>, fallback: T) -> T {
    var best = fallback
    for x in xs {
        if x > best {
            best = x
        }
    }
    best
}

// A map key must be hashable and copyable.
fn tally<K: Hash>(keys: List<K>) -> Map<K, Int> {
    var out = Map<K, Int>()
    for k in keys {
        out[k] = (out[k] ?? 0) + 1
    }
    out
}
```

An `interface` declares functions over `Self`, and a type meets it only where a
`conform Type to Interface` block says so. There are no `trait`, `impl` or `where`
forms. A call through a bound reaches the conforming type's function:

```wzi title="examples/v0.3/interfaces.wzi"
interface Describe {
    fn describe(value: Self) -> String
}

struct Point {
    x: Int
    y: Int
}

conform Point to Describe {
    fn describe(point: Point) -> String {
        "({point.x}, {point.y})"
    }
}

// A function with a bound is called, not passed: a closure makes the call.
fn describe_all<T: Describe>(values: List<T>) -> String {
    values.map(fn(value) { value.describe() }).join(", ")
}
```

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

```wzi title="examples/v0.2/effects.wzi"
// Bare signature: this cannot touch the world, and the compiler guarantees it.
fn score(views: Int, likes: Int) -> Int {
    views + likes * 10
}

// Effects are transitive and exact: this reaches an fs.read primitive, so its
// clause says so. Deleting the call makes the clause a compile error until
// `wzi fix` removes it.
fn cached(path: String) -> Bool uses fs.read {
    fs.exists(path)
}

fn main() uses env, fs.read, io, time {
    let total = score(120, 8)

    // The closure reaches fs.read, so `main` pays for it, through `retry`,
    // which says nothing about fs at all.
    let warm = retry(2, fn() { cached("no-such-cache.bin") })

    print("score {total}, cached: {warm}, args: {env.args().len()}")
}
```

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

```wzi title="examples/v0.3/capabilities.wzi"
// Capabilities as values: main narrows the root it was handed, and each collaborator
// holds exactly what it was given, not because a sandbox watches it but because no
// other authority exists in its world.
//
//   wzi run examples/v0.3/capabilities.wzi --allow fs --allow io

import std.fs

fn reach(label: String, dir: fs.Dir) -> String uses fs.read {
    match dir.read_text("../outside.txt") {
        Ok(_) => "{label} left its root"
        Err(fs.Error.Denied(denial)) => "{label} stays inside: {denial.enforcer}"
        Err(_) => "{label} found nothing"
    }
}

fn save(dir: fs.Dir) -> String uses fs.write {
    match dir.write_text("note.txt", "x") {
        Ok(_) => "the reader wrote"
        Err(fs.Error.Denied(denial)) =>
            "the reader needs {denial.required} and holds {denial.granted}"
        Err(_) => "the write failed"
    }
}

fn watch(handed: Delegated<fs.Dir>) -> String uses fs.read {
    reach("the worker", receive(handed))
}

fn visible(view: fs.Dir) -> String uses fs.read {
    match view.exists("no-such-entry") {
        Ok(found) => "readable, found {found}"
        Err(fs.Error.Denied(denial)) => "denied, it holds {denial.granted}"
        Err(_) => "failed"
    }
}

fn main(caps: Caps) uses fs, io {
    let reader = fs.read_only(caps, ".").unwrap()
    print(reach("the reader", reader))
    print(save(reader))
    scope {
        let worker = spawn watch(delegate(reader))
        print(worker.join())
    }
    let (view, revoker) = revocable(reader)
    print("before revoking: {visible(view)}")
    close(revoker)
    print("after revoking: {visible(view)}")
}

test "a narrowed directory cannot write or leave its root" (caps: Caps) {
    let data = fs.read_only(caps, ".").unwrap()
    assert data.write_text("note.txt", "x").is_err()
    assert data.read_text("../outside.txt").is_err()
}
```

`wzi run examples/v0.3/capabilities.wzi --allow fs --allow io` prints:

```text title="examples/v0.3/capabilities.stdout"
the reader stays inside: HostEnforcement
the reader needs fs.write and holds fs.read
the worker stays inside: HostEnforcement
before revoking: readable, found false
after revoking: denied, it holds nothing: it was revoked
```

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

```wzi title="examples/site/resources.wzi"
import std.io

resource Notebook {
    title: String
    pages: List<String>
}

fn close(notebook: Notebook) uses io {
    let Notebook(title, pages) = notebook
    print("shelved {title}: {pages.len()} pages")
}

fn write(notebook: inout Notebook, page: String) uses io {
    notebook.pages.push(page)
}

fn main() uses io {
    var notebook = Notebook(title: "field notes", pages: [])
    write(&notebook, "a heron at dawn")
    close(notebook)
}

test "the owner can mutate then consume a resource" {
    var notebook = Notebook(title: "test", pages: [])
    write(&notebook, "one")
    assert notebook.pages == ["one"]
    close(notebook)
}
```

It prints:

```text title="examples/site/expected/resources.stdout"
shelved field notes: 1 pages
```

A named binding holds its value until its block ends, and a by-value parameter until its
function returns; a `read` or `inout` parameter is the caller's. Whatever is still live then is
cleaned up newest first, which for a resource is an implicit `close`. The same cleanup runs on
every exit: `return`, a failing `try`, `break`, `continue`, a panic or cancellation.
`let _ = value` cleans a value up on the spot. A temporary goes with what consumes it: passed to
a function, it is released when that call returns; iterated by `for`, when the loop ends. Within
one value the last part goes first: the last field of a struct, the last element of a list. A
resource taken apart with its constructor pattern is finished, so no `close` follows.

```wzi title="examples/site/cleanup.wzi"
resource Room {
    name: String
}

struct Suite {
    hall: Room
    study: Room
}

fn close(room: Room) uses io {
    let Room(name) = room
    print("lock the {name}")
}

fn relabel(room: Room) -> Room {
    let Room(name) = room
    Room(name: "former {name}")
}

fn visit() uses io {
    let suite = Suite(hall: Room(name: "hall"), study: relabel(Room(name: "office")))
    let lofts = [Room(name: "east loft"), Room(name: "west loft")]
    print("visiting the {suite.hall.name} and {lofts.len()} lofts")
}

fn flood(room: inout Room) uses io {
    panic("a pipe burst in the {room.name}")
}

fn main() uses io {
    let attic = Room(name: "attic")
    let _ = attic
    print("the attic is locked already")

    visit()

    let outcome: Result<(), Fault> = supervise {
        var kitchen = Room(name: "kitchen")
        flood(&kitchen)
    }
    if let Err(fault) = outcome {
        print(fault.message())
    }
}
```

It prints:

```text title="examples/site/expected/cleanup.stdout"
lock the attic
the attic is locked already
visiting the hall and 2 lofts
lock the west loft
lock the east loft
lock the former office
lock the hall
lock the kitchen
a pipe burst in the kitchen
```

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

```wzi title="examples/site/concurrency.wzi"
fn square(value: Int) -> Int {
    value * value
}

fn square_pair(left: Int, right: Int) -> List<Int> {
    scope {
        let a = spawn square(left)
        let b = spawn square(right)
        [a.join(), b.join()]
    }
}

fn main() uses io {
    print("{square_pair(6, 7)}")
}

test "a scope joins both tasks" {
    assert square_pair(3, 4) == [9, 16]
}
```

It prints `[36, 49]`. A task captures copies of what it uses and moves in the resources it
uses, so it never shares mutable state with its parent. The first child to panic cancels
its siblings and the panic leaves the `scope`; an `Err` a task returns is just its value.
Tasks talk through a `Channel<T>` from `channel(capacity)`: `send`, `receive` (an `Option`,
`None` once closed and drained) and `close`. Capacity 0 is a rendezvous. Sending on a closed
channel panics, so the producer closes the channel after its last `send`, and the consumer
reads with `while let` until `None`:

```wzi title="examples/site/channel.wzi"
fn countdown(ticks: Channel<Int>, from: Int) {
    var left = from
    while left > 0 {
        ticks.send(left)
        left -= 1
    }
    ticks.close()
}

fn collect(ticks: Channel<Int>) -> List<Int> {
    var seen: List<Int> = []
    while let Some(tick) = ticks.receive() {
        seen.push(tick)
    }
    seen
}

fn main() uses io {
    let ticks: Channel<Int> = channel(1)
    let seen = scope {
        let _ = spawn countdown(ticks, 3)
        collect(ticks)
    }
    print("{seen}")
}
```

It prints `[3, 2, 1]`.

The scope's owner stops a task it no longer needs with `t.cancel()`. The task unwinds at its
next checkpoint, cleaning up as on any exit, and the scope swallows the cancellation; nothing
can catch it. Loops pass checkpoints too, so even `loop {}` is stopped. A `Task` is never copied and never enters another task, so its owner joins it or
cancels it, once. `close` belongs to the sender, and a send on a closed channel panics: a
consumer that has read enough cancels the producer instead. A timeout races the work against a
`time.sleep_ms` timer in one channel and cancels both.

```wzi title="examples/v0.2/cancellation.wzi"
// The consumer decides when to stop. It does not close the channel, which
// belongs to the sender: it cancels the producer.
fn sum_first(count: Int) -> Int {
    let numbers: Channel<Int> = channel(4)
    scope {
        let producer = spawn naturals(numbers)
        var total = 0
        for _ in 0..count {
            total += numbers.receive() ?? 0
        }
        producer.cancel()
        total
    }
}

// A deadline is a race in one channel: the work and a timer each send, the
// owner takes the first message and cancels both.
fn answer_within(ms: Int) -> Int? uses time {
    let first: Channel<Int?> = channel(2)
    let replies: Channel<Int> = channel(0)
    scope {
        let work = spawn first.send(Some(slow_answer(replies)))
        let timer = spawn {
            time.sleep_ms(ms)
            first.send(None)
        }
        let answer = first.receive() ?? None
        work.cancel()
        timer.cancel()
        answer
    }
}
```

`supervise { body }` runs the body as its own task and is a `Result<T, Fault>`: a panic in
the body comes back as `Err(fault)` after the body has cleaned up, and the rest of the
program goes on. `fault.message()` describes it. A body that gives no value, such as one that
ends in `panic`, fixes no `T`: annotate the binding, `let r: Result<(), Fault> = supervise { }`.

```wzi title="crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.wzi"
struct Request {
    id: Int
    items: List<Int>
}

fn route(req: Request) -> Int {
    req.items[req.id]
}

fn handle(req: Request) -> String {
    match supervise {
        route(req)
    } {
        Ok(total) => "request {req.id} -> {total}"
        Err(fault) => "request {req.id} failed: {fault.message()}"
    }
}

fn main() uses io {
    let items = [10, 20, 30]
    for id in 0..5 {
        print(handle(Request(id: id, items: items)))
    }
}
```

It prints:

```text title="crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.stdout"
request 0 -> 10
request 1 -> 20
request 2 -> 30
request 3 failed: index 3 is out of bounds (length 3)
request 4 failed: index 4 is out of bounds (length 3)
```

**Share state through a task that owns it and a channel.** At M6, actors take over that job
([chapter 16](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/spec/16-actors.md)), and `actor` is a reserved word until then. An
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

```wzi title="examples/v0.1/tests.wzi"
// Test blocks are first-class: `wzi test` runs them; `wzi run` ignores them.
// `assert` works anywhere, with an optional interpolated message.

fn percentage(part: Int, whole: Int) -> Int {
    assert whole != 0, "percentage of a zero whole (part was {part})"
    part * 100 / whole
}

// default values + optional labels: callers pass only what differs
fn clamp(x: Int, low: Int = 0, high: Int = 100) -> Int {
    assert low <= high
    if x < low { low } else if x > high { high } else { x }
}

test "percentage" {
    assert percentage(1, 4) == 25
    assert percentage(2, 3) == 66 // integer division truncates toward zero
}

test "clamp" {
    assert clamp(5, 0, 10) == 5 // positional
    assert clamp(-5) == 0 // defaults
    assert clamp(50, high: 10) == 10 // label to skip the middle
}

fn main() uses io {
    print("28 of 40 is {percentage(28, 40)}%. Now run: wzi test")
}
```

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

```wzi title="crates/wizc/tests/programs/projects/shapes/src/geometry.wzi"
pub struct Rect {
    width: Int
    height: Int
}

pub fn area(rect: Rect) -> Int {
    rect.width * rect.height
}

pub fn square(side: Int) -> Rect {
    Rect(width: side, height: side)
}
```

```wzi title="crates/wizc/tests/programs/projects/shapes/src/main.wzi"
import geometry
import geometry.Rect

fn main() uses io {
    let room = Rect(width: 3, height: 4)
    print("{room.area()} square metres")
    print("{geometry.square(2).area()} for the square")
}
```

```wzi title="crates/wizc/tests/programs/projects/shapes/tests/geometry_test.wzi"
import geometry

test "a square's area is its side squared" {
    assert geometry.square(5).area() == 25
}
```

`room.area()` reaches `geometry.area` because `geometry` declares `Rect`. The package file
names the package, its language `level` (absent, the first level, `2026`) and the oldest
`toolchain` that builds it; a toolchain that cannot read the level or is older refuses before
anything compiles. `wzi new` writes both keys. `wzi add name` adds a dependency and pins it in
`wzi.lock`, and `import name.module` uses one:

```toml title="crates/wizc/tests/programs/levels/2026/pinned/wzi.toml"
[package]
name = "pinned"
version = "0.1.0"
level = "2026"
toolchain = "0.0.1"
```

## The standard library

The prelude needs no import. A host module is imported as `import std.name`, and a
function that calls it declares the module's effect. `io.read_line()` gives `Ok(Some(line))`
for the next line of standard input without its line break, `Ok(None)` at the end and
`Err(Utf8Error)` for a line that is not UTF-8, so `while let` over `try` reads it all:

```wzi title="crates/wizc/tests/programs/stdio/words_are_read_until_input_ends.wzi"
import std.io

fn counted() -> Result<Map<String, Int>, Utf8Error> uses io {
    var counts = Map<String, Int>()
    while let Some(line) = try io.read_line() {
        for word in line.split(" ") {
            counts[word] = (counts[word] ?? 0) + 1
        }
    }
    Ok(counts)
}

fn main() uses io {
    let counts = match counted() {
        Ok(counts) => counts
        Err(_) => panic("standard input is not UTF-8")
    }
    var ranked: List<(String, Int)> = []
    for (word, count) in counts {
        ranked.push((word, count))
    }
    ranked.sort_by_key(fn((word, count)) { (-count, word) })
    for (word, count) in ranked {
        print("{word} {count}")
    }
    print("{counts.values().sum()} words")
}
```

Given `the cat`, `sat on the mat` and `the end` on standard input, it prints:

```text title="crates/wizc/tests/programs/stdio/words_are_read_until_input_ends.stdout"
the 3
cat 1
end 1
mat 1
on 1
sat 1
8 words
```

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

The [prelude inventory](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/spec/prelude-inventory.md) lists every signature of the prelude and of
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

```wzi title="examples/v0.3/http_service.wzi"
// A preview service. `std.http` runs every request under `supervise`, so a handler that
// panics answers 500 for its connection and nothing else. The session token is minted once,
// inside a supervised domain, from the one `secrets.Source` this program narrows from its root.
//
//   wzi run examples/v0.3/http_service.wzi --allow fs.read:. --allow io --allow secrets --allow net.listen:127.0.0.1:8080 --allow net.connect:127.0.0.1:8080
//   curl 'http://127.0.0.1:8080/greet?name=Ada'
//   curl 'http://127.0.0.1:8080/readme'
//   curl 'http://127.0.0.1:8080/upstream'
//   curl -H 'x-preview-token: <the token printed at start>' http://127.0.0.1:8080/preview

import std.fs
import std.http
import std.json
import std.net
import std.secrets

struct Greeting {
    name: String
    message: String
}

struct Session {
    id: String
    token: Secret
}

fn open_session(handed: Delegated<secrets.Source>, id: String) -> Session uses secrets {
    Session(id: id, token: secrets.token(receive(handed), 32))
}

fn verify(session: Session, presented: String) -> Bool {
    secrets.equal(session.token, secrets.wrap(presented))
}

fn greet(req: http.Request) -> http.Response {
    let name = req.param("name") ?? "stranger"
    let body = Greeting(name: name, message: "Hello, {name}!")
    http.ok(json.write(body)).with_header("content-type", "application/json")
}

fn health(_req: http.Request) -> http.Response {
    http.ok("up")
}

fn preview(req: http.Request, session: Session) -> http.Response {
    match req.header("x-preview-token") {
        Some(presented) =>
            if verify(session, presented) {
                http.ok("preview {session.id}")
            } else {
                http.respond(401, "the token does not match")
            }
        None => http.respond(401, "a preview token is required")
    }
}

fn readme(root: Caps) -> http.Response uses fs.read {
    match fs.read_only(root, ".") {
        Ok(dir) => match dir.read_text("README.md") {
            Ok(text) => http.ok(text)
            Err(_) => http.respond(500, "reading README.md failed")
        }
        Err(_) => http.respond(500, "opening the read-only directory failed")
    }
}

fn upstream(root: Caps, port: Int) -> http.Response uses net.connect {
    match net.host(root, "127.0.0.1") {
        Ok(host) => match http.endpoint("http", host, port, "/") {
            Ok(endpoint) => match http.get(endpoint, "/health") {
                Ok(body) => http.ok("upstream: {body}")
                Err(error) => http.respond(502, "upstream: {http.message(error)}")
            }
            Err(error) => http.respond(500, http.message(error))
        }
        Err(_) => http.respond(500, "the upstream host is unavailable")
    }
}

fn route(req: http.Request, session: Session, root: Caps, port: Int) -> http.Response
    uses fs.read, net.connect
{
    match req.path() {
        "/greet" => greet(req)
        "/health" => health(req)
        "/readme" => readme(root)
        "/upstream" => upstream(root, port)
        "/preview" => preview(req, session)
        _ => http.not_found()
    }
}

fn main(caps: Caps) uses fs.read, io, net, secrets {
    let source = secrets.source(caps)
    let session = match supervise {
        open_session(delegate(source), "preview")
    } {
        Ok(opened) => opened
        Err(fault) => panic("minting the session failed: {fault.summary()}")
    }
    let host = net.host(caps, "127.0.0.1").unwrap()
    let listener = net.listen(host, 8080).unwrap()
    let port = net.local_port(listener)
    print("listening on :{port}")
    print("preview token {secrets.expose(session.token).unwrap()}")
    http.serve(caps, listener, fn(req, root) { route(req, session, root, port) })
}
```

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
[`idioms.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/main/examples/site/idioms.wzi), which runs.

| You write | `wzi check` says | Write |
| --- | --- | --- |
| `"item: " + name` | error[no-string-plus]: `+` is numeric: combine strings with interpolation: "{a}{b}" | `print("total: {n}, go: {go}")` |
| `let n = text.parse_int()?` | error[bare-question]: `?` marks an optional type; in an expression use `??`, `?.`, or prefix `try` | `let n = try text.parse_int()` |
| `async fn fetch(id: Int) -> String {` | error[expected-item]: expected an item: `import`, `struct`, `enum`, `interface`, `conform`, `fn`, `let`, or `test` | `fn fetch(id: Int) -> String {`: any function may wait |
| `await fetch(1)` | error[unknown-name]: cannot find `await`, then error[expected]: expected a newline to end the statement | `scope {`<br>`let page = spawn fetch(1)`<br>`print(page.join())` |
| `Light::Red` | error[no-path-colons]: Wizzy paths are written with `.`: `std.io`, not `std::io` | `let light = Light.Red` |
| `a and b` | error[no-word-operators]: Wizzy writes `and` as `&&`: the boolean operators are `&&`, `\|\|` and `!` | `let go = !stopped && light != Light.Green` |
| `n++` | error[no-increment]: Wizzy has no ++ operator | `n += 1` |
| `let x = 1;` | error[no-semicolons]: Wizzy has no semicolons | End the statement with the line |
| `/* note */` | error[no-block-comments]: Wizzy has no block comments: a comment is `//` to the end of the line | One `//` per line |
| `else {` | error[else-on-its-own-line]: `else` continues the line its `}` is on: write `} else {` | `} else {` |
| `impl Point {` | error[no-user-traits]: Wizzy has no `impl` blocks: a `conform` block supplies an interface's functions, which stay ordinary functions | `fn norm(p: Point) -> Int {`<br>`print("{p.describe()} has norm {p.norm()}")`<br>`conform Point to Describe {` |
| `fn bump(n: &mut Int) {` | error[no-pointers]: Wizzy has no reference types: a parameter the function changes is written `name: inout T`, and every other value is passed as itself | `fn bump(n: inout Int) {`<br>`bump(&n)` |
| `null` | error[unknown-name]: cannot find `null`. Wizzy has no null: an absent value is `None`, and a type that may be absent is `Option<T>` | `None` |
| `name[0]` | error[no-string-index]: strings aren't bracket-indexable: iterate `chars()` or use `s.slice(range)` / `s.byte_slice(range)` | `let initial = items[0].name.slice(0..1)` |
| `total += 1` | error[immutable]: `total` is immutable: declare it with `var` to mutate it | `var n = 0` |
| `item.count += 1`, in `for item in stock` | error[immutable]: `item` is immutable: declare it with `var` to mutate it. The binder is a copy, so `var` would change nothing | `for i in 0..items.len() {`<br>`items[i].count += 1` |
| `'rows: for row in grid {` | error[no-loop-labels]: Wizzy has no loop labels: `break` and `continue` apply to the nearest loop, and leaving an outer loop is a `return` from a function that holds the loops | `return Some(n)` |
| `fn helper(x: Int) -> Int {`, inside a body | error[local-named-function]: named functions are declared at module scope; a local function value uses `let name = fn(...) { ... }` | `let double = fn(x: Int) -> Int { x * 2 }` |
| `fn cached(path: String) -> Bool {`, calling `fs.exists` | error[missing-effect]: `cached` uses fs.read but its signature does not say so | `fn cached(path: String) -> Bool uses fs.read {`, or run `wzi fix` |
| `close(t)`, a second time | error[use-after-move]: this linear value was already moved | Lend it instead: `fn write(notebook: inout Notebook, page: String) uses io {` |
| `swap(&xs[0], &xs[1])` | error[exclusivity]: `xs` is passed inout twice with overlapping paths: two inout paths must be statically disjoint fields | `items.swap(0, 1)` |
| `let job = Job(work: fn() -> Int { pass_on(caps, out) })`, with `work: fn() -> Int` | error[capability-crossing]: this function value holds `caps`, a capability, but a function type with no `uses` holds none: delegate it first and hand over the value, as `let handed = delegate(caps)`, pass `caps` in as a parameter, or write the authority it is for into the type with `uses` | `speak: fn() uses io` |
| `let t = spawn work()` | error[spawn-outside-scope]: `spawn` needs an enclosing `scope` | `scope {`<br>`let page = spawn fetch(1)` |
| `let add = fn() { n += 10 }` | error[escaping-capture]: `n` is captured by value in an escaping closure | `let add_ten = fn(total: Int) -> Int { total + 10 }` |
| `Int(String)`, a variant | error[reserved-variant-name]: variant `TokenKind.Int` would take `Int(...)` from the built-in `Int` | Any name that is not a conversion, such as `Number(String)` |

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

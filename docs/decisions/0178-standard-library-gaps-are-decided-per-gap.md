# ADR-0178: Standard library gaps are decided per gap

- Status: accepted
- Date: 2026-11-02
- Amends: [ADR-0094](0094-the-evidence-gated-collection-surface-lands.md) in its map entry bullet
- Extends: [ADR-0051](0051-ranges-are-values.md) (a `Range` gains a descending companion, not a
  direction)
- Amended by: the owner's 2026-11-10 decisions (see the amendment note below)
- Extended by: [ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) (item 3's place question is answered: no call yields a place)
  and [ADR-0207](0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md) (how G-112 obtains graph domains)

## Problem

G-056 asked whether grammar should grow for ranges, entry APIs, builders and graph algorithms, and
it held at `80cf76c` with those questions recorded but not all answered.
[WZA-015](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/findings/WZA-015-remaining-library-gaps.md)
still lists descending ranges as the open `Range` decision. ADR-0094 says of a map entry API that the
recorded three lines stay and that the finding is left open, although `insert_if_absent` has since
landed. Each of these invites a general mechanism. Each also has a small answer, and the general
mechanisms have few programs behind them.

## Program

[LC10](../../evals/leetcode/problems/lc0010_regular_expression_matching.wzi) and
[LC238](../../evals/leetcode/problems/lc0238_product_of_array_except_self.wzi) spell a descending
loop as an ascending one plus a subtraction: `let i = text.len() - back_i`. A grouped insert is
`groups.insert_if_absent(key, [])` followed by `groups[key].push(word)`
([chapter 3](../spec/03-types.md#collections)). WZA-015's table names the programs behind `pow`,
`List.remove(i)` and `Set.to_list()`.

## Decision

**Each gap gets the smallest answer its programs need, and none of them grows the grammar.**

1. **Ranges.** `Range` stays as ADR-0051 defines it: ascending, a window, a slice bound.
   `(a..b).reversed()` returns `Stride`, an opaque prelude type that `for` accepts and that a slice
   does not, so `xs[r.reversed()]` is a type error. `for` keeps a closed iterable set and still does
   not consume an iterator. `for` over `Iterator` conformers is added only when packages need it.
   There is no `step_by` until a program asks for one.
2. **Row G-083 owns the small gaps.** `Stride`, `map(Range, f)`, and WZA-015's small prelude gaps:
   `pow`, `List.remove(i)` and `Set.to_list()`. It is an M2 row with no dependency, so it does not
   delay the rows around it. An open-ended slice stays `xs[i..xs.len()]`.
3. **Map entries.** A map entry stays `insert_if_absent` plus the keyed place. This replaces
   ADR-0094's sentence that the finding is left open: it is answered, with those two statements.
   Whether a call may yield a scoped place is a question for G-096's M3 design point, as one
   mechanism for `Map` and `Arena`. It has no row now.
4. **Builders.** No language feature. A builder is `var`, `for` and `push`, and construction is
   labels, defaults, `Type(..base, field: v)` and constructor functions.
5. **Graphs.** No library module of graph algorithm helpers until a consumer needs one, and the first
   code is plain functions. G-096's owned graph domain, `Arena<T>` and `Graph<Node, Edge>` under
   [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md), is a separate commitment and stands.

## Rejected

- **A direction bit on `Range`.** Every `Range` consumer, slices first, would have to handle a state
  it never had, and a descending window would become a runtime refusal instead of a type error.
- **`for` over `Iterator` conformers now.** The conformers that would use it live in packages, which
  do not exist, and the prelude's own collections do not conform. It is the larger change, and
  `Stride` needs none of it.
- **A place-yielding call now, with `Map.entry` as its first use.** The mechanism fits the value
  model: Swift's accepted yielding accessors lend a value "without requiring a copy", and a Hylo
  subscript must reach exactly one `yield` on every path. But its demand here is one two-line idiom
  and an unbuilt `Arena`, so it waits for the design that has both in front of it.
- **Comprehensions, result builders and struct-field defaults.** A comprehension is a second spelling
  of a loop, against [ADR-0117](0117-one-spelling-per-loop-intent.md). Swift's result builders make
  `break`, `continue`, `return` and `defer` ill-formed in a transformed body, which is a rewrite the
  reader has to predict. RFC 3681 says the need for the builder pattern "is greatly reduced with
  `struct` field defaults"; labels and defaults already do that job here.
- **A `std.graph` module over a small interface, now.** Neither `Graph` nor its consumer exists, and
  an interface shaped before them is a guess. Paul Moore's warning on Python's `graphlib` applies: "the
  stdlib is not the place for working out the best design for something like this."

## Interactions

- **Memory:** `Stride` is a plain value, and `for` over it allocates nothing, like a `Range`.
  `map(Range, f)` allocates the list it returns, and `Set.to_list()` allocates a list of every member.
  `List.remove(i)` moves every element after `i`, and like any write to a shared list it first copies
  what it writes.
- **Effects, authority, concurrency:** `map(Range, f)` calls `f` and forwards its behavior, like the
  `map` rows in the [prelude inventory](../spec/prelude-inventory.md), which say "forwards callback".
  Nothing else here calls back into user code, and nothing here needs authority.
- **Tooling:** G-083 adds prelude rows to the generated inventory when it lands. No page describes
  `Stride` as shipped before then.
- **Native and component boundaries:** `for` over `Stride` is implemented on every backend that
  implements `for`, with G-083's acceptance.
- **Self-hosting:** the M3 design document names how G-112 obtains graph domains
  ([decision points](../../ROADMAP.md#decision-points)). No temporary API is added for it.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). Everything is additive, and no
existing program changes meaning. `Stride` is planned, not implemented.

## Acceptance

G-083's row: the spellings run on every backend, an empty range reversed runs zero times, a reversed
inclusive range ending at `Int`'s maximum terminates, and `xs[r.reversed()]` is refused. Until it
holds, [`crates/wizc/tests/program.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/program.rs) and `scripts/lanes.py --check` hold the row's place in the
plan.

## Rationale

The first three answers cost one type, a few prelude functions and two already shipped statements. The
general mechanisms each cost a law, and each would be spent on a corpus that has not needed it yet.
Stating the small answer now keeps the door open: every general mechanism here is additive, and the
freeze covers what compiles ([ADR-0122](0122-the-freeze-covers-what-compiles.md)). A separate
descending type follows Kotlin's model, where a progression has "the `first` element, the `last`
element, and a non-zero `step`" (`cited`), and stopping on reaching `last` is what keeps the loop
from overflowing.

Sources read for this record: [Kotlin's ranges and progressions](https://kotlinlang.org/docs/ranges.html),
which describes `downTo` and not `reversed()`;
[SE-0474](https://raw.githubusercontent.com/swiftlang/swift-evolution/main/proposals/0474-yielding-accessors.md);
[Hylo's subscripts](https://docs.hylo-lang.org/language-tour/subscripts), a language tour, so design
precedent and not proof at scale; [SE-0289](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0289-result-builders.md);
[RFC 3681](https://rust-lang.github.io/rfcs/3681-default-field-values.html); and
[the `graphlib` thread](https://discuss.python.org/t/enhancements-to-graphlib/11067).

## Revisit if

- Packages arrive and a real collection needs `for`: add `for` over `Iterator` conformers, with what
  that does to the iterable set and to `for does not consume` stated in the superseding record.
- A program needs `step_by`, or a third descending spelling appears because `Stride` reads badly.
- G-096's M3 design adopts a yielded place: a record then says what happens to `insert_if_absent`.
- A crucible repeats expression-position collection building and reads materially worse.
- G-112's compiler shares a graph routine across two representations.

**Amended 2026-11-10.** `Stride` is implemented: `(a..b).reversed()` returns an opaque prelude `Stride`
over one `Range`, `for` walks it downward on the VM, the tree walker and the native tier, and a literal
reversed range in a `for` head builds no value on the VM. `pow` has `checked_pow`, `num.wrapping_pow`
and `num.saturating_pow` partners under ADR-0090. The exponent is a `Uint32` (owner decision
2026-11-10), so a negative power is a type error rather than a trap and ADR-0090's list needs no new entry.

**Amended 2026-11-21.** The compiler written in Wizzy needs two more `List` operations, and each gets
the smallest answer, as `remove` did: two prelude functions written in Wizzy, so every backend runs
them with no new primitive. `truncate(items: inout List<T>, length: Int)` pops from the back until
`length` remain, abandoning each removed element as the list's own cleanup plan would, back to front,
so a removed resource is closed and the caller's row carries its `close`; a `length` at or past the
end changes nothing, and a negative one panics. `extend(items: inout List<T>, more: List<T>)` pushes
`more`'s elements in order. `more` is an ordinary by-value argument, so a temporary moves, a named
list of copyable elements is shared and copied only if written, and a named list of resources moves
and is dead afterwards. Neither takes a range, a count from the end or a second spelling.

**Amended 2026-11-21.** The Wizzy compiler writes a source back out from its tokens, appending a range
of one `Bytes` onto another, which `push` does a byte at a time and `concat` does by building a new
value. `Bytes` already replaces a range in place with slice assignment, so the smallest answer is one
prelude function in Wizzy over it, named as `List`'s is: `extend(data: inout Bytes, more: Bytes)`
assigns `more` to the empty range at `data`'s end. `data[a..b]` is the range to append, and it shares
its source's storage, so nothing is copied but the appended bytes. No primitive, range parameter or
second spelling is added.

**Amended 2026-11-21.** Three more gaps the Wizzy compiler met, each with the smallest answer.
- **Display width.** `std.unicode` is a standard module written in Wizzy with one function,
  `width(text: String) -> Int`: the terminal columns of `text` as stage 0's `unicode-width` 0.2.3 crate
  (Unicode 18.0) measures a string outside an East Asian context. A code point takes 0, 1 or 2 columns,
  3 for U+17D8, and a control character 1, from the crate's own table kept as runs searched by halves;
  the crate's sequence rules are taken too, by the same right-to-left fold over its states: a
  carriage return before a line feed, emoji ZWJ, modifier, presentation and keycap sequences, flags, text presentation, curly quotes before
  U+FE01, and the Arabic, Hebrew, Buginese, Khmer, Lisu, Old Turkic, Tifinagh and Kirat Rai ligatures.
  It is a module, not a prelude function, so its table is loaded only by a program that imports it.
- **One-sided trims.** `trim_start(String) -> String` and `trim_end(String) -> String` drop the
  whitespace `trim` drops, from one end, as prelude functions in Wizzy.
- **Shortening `Bytes`.** `truncate(data: inout Bytes, length: Int)` and
  `pop(data: inout Bytes) -> Uint8?` are shaped like `List`'s, as prelude functions over slice
  assignment; a negative length panics.


**Amended 2026-11-22.** The Are We Fast Yet port of CD needs `sin` and `cos`, and ordinary numeric code
needs the rest of the elementary functions, so `std.math` is a standard module written in Wizzy: `sin`,
`cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `ln`, `log10`, `pow`, `floor`, `ceil` on `Float`, the
constants `pi` and `e`, and a `checked_` form for each function whose result a `Float` may not hold
(`asin`, `acos`, `exp`, `ln`, `log10`, `pow`), as `sqrt` has. Each is a port of FreeBSD msun's binary64
routine (`k_sin`, `k_cos`, `k_tan`, `e_rem_pio2` with `k_rem_pio2`'s Payne and Hanek reduction,
`e_asin`, `e_acos`, `s_atan`, `e_atan2`, `e_exp`, `e_log`, `e_log10`, `e_pow`), so it uses only binary64
arithmetic and `num.to_bits` and `num.from_bits`: every engine and host computes the same bits, and a
replay reproduces them. A host libm was rejected because glibc, the Windows CRT and macOS round some
inputs differently, and correctly rounded libraries are not on every host. `sqrt` stays in the prelude.
For raw floats the module adds `infinity` and `nan` as `Float64` constants and `is_nan`, `is_infinite`
and `is_finite` for `Float32` and `Float64`. Raw floats keep ADR-0134's rule: no `==` and no ordering,
`num.total_key` for an order and `num.to_bits` for identity; `Float` stays finite.

**Amended 2026-12-07.** Euclidean division on `Int`: `div_euclid(a, b)` and `rem_euclid(a, b)`, prelude
functions in Wizzy over `/` and `%`, so a zero divisor and `Int`'s minimum over `-1` fail exactly as
those operators do. The remainder is always in `0..|b|` and `a == div_euclid(a, b) * b + rem_euclid(a, b)`.
Euclidean over floored, after Boute's "The Euclidean definition of the functions div and mod" (1992) and
Leijen's "Division and Modulus for Computer Scientists" (2001), which find it the only one of the three
whose remainder never depends on the divisor's sign; the two agree for a positive divisor, the case
Python's `//` and `%`, Haskell's `div` and `mod` and Zig's `@divFloor` and `@mod` serve, and Rust's
`div_euclid` and `rem_euclid` give the spelling. Only `Int`: the sized integers get a pair when a
program needs one, and an unsigned `/` is already Euclidean.

**Amended 2026-12-07.** `std.math` completes IEEE 754's roundToIntegral family beside `floor` and `ceil`:
`round(x)` and `trunc(x)`, `Float -> Float` in Wizzy over `floor`, so every engine gives the same bits. A
tie goes away from zero (`round(2.5)` is `3.0`, `round(-0.5)` is `-1.0`), IEEE 754's
roundToIntegralTiesToAway and C's `round`: the meaning `round` has in C, Rust, Go, Swift and Zig, each of
which spells ties-to-even differently (`rint`, `round_ties_even`, `RoundToEven`), so a ported program gets
the answer it expects. `round(x)` compares `x - floor(x)` with `0.5`, exact below 2^52, so
`0.49999999999999994` rounds to `0.0` where `floor(x + 0.5)` would give `1.0`. No new conversion: the
checked `Float` to `Int` conversion is `checked_int`, which truncates and answers `None` out of range, and
`Float` holds no NaN or infinity; a raw float reaches it through `checked_float`.

**Amended 2026-12-07.** Character classes beyond ASCII: `is_alpha(String) -> Bool` and
`is_space(String) -> Bool`, shaped as the `is_ascii_` predicates (true for a non-empty string whose
every character holds), over Unicode's `Alphabetic` derived property and `White_Space` property at
Unicode 17.0. The tables are the ones the toolchain already carries, Rust core's `char::is_alphabetic`
and `char::is_whitespace` (the version `char::UNICODE_VERSION` names), so no table or dependency is
added and the engines and the oracle answer alike; `std.unicode` carries only display widths.
`Alphabetic` rather than General_Category L, as Swift's `Character.isLetter` and Rust's
`is_alphabetic` take it: it adds the letter numbers (`Ⅷ`) and the combining marks that are part of a
letter, which a word splitter wants, and it is the table at hand. `White_Space` is what `trim` drops, so
the two agree. A toolchain update that moves Rust to a newer Unicode moves these with it.

**Amended 2026-12-07.** `parse_float32(String) -> Result<Float32, ParseError>` reads text to a binary32
correctly rounded, as IEEE 754 requires of conversion from decimal: once, to nearest with ties to even.
`Float32(text.parse_float())` rounds twice and can land on the wrong neighbour (`1.00000005960464477539063`
rounds to `1 + 2^-24` as a binary64, a binary32 tie, then down to `1.0`), and the compiler written in Wizzy
needs a `Float32` literal's exact bits. It reads `parse_float`'s spellings with Rust's `f32::from_str`
(Clinger's algorithm with the Eisel-Lemire fast path, correctly rounded), and keeps what a raw float
holds: an overflowing spelling is an infinity, an underflowing one a zero, and `inf` and `nan` parse.

# Wizzy v0.1 Spec, 3. Types

This chapter defines Wizzy's types: scalars and numerics, structs, enums, generics, `Option`
and `Result`, the collections, `Bytes`, and the concurrency handles.

Decisions: [ADR-0012 (generics in v0.1)](../decisions/0012-generics-in-v01.md),
[ADR-0013 (numerics)](../decisions/0013-numeric-semantics.md),
[ADR-0015 (object model)](../decisions/0015-object-model.md),
[ADR-0058 (Float is total)](../decisions/0058-float-is-total.md),
[ADR-0065 (type syntax)](../decisions/0065-type-syntax.md),
[ADR-0067 (`Set` and `Deque`)](../decisions/0067-set-and-deque.md),
[ADR-0069 (Float order)](../decisions/0069-float-order-agrees-with-equality.md),
[ADR-0073 (bitwise `Int`)](../decisions/0073-bitwise-int-uses-the-fixed-width-pattern.md),
[ADR-0077 (ordering keys)](../decisions/0077-ordering-keys-are-evaluated-before-mutation.md),
[ADR-0079 (explicit type application)](../decisions/0079-one-explicit-type-application.md),
[ADR-0081 (opaque types)](../decisions/0081-opaque-types-seal-construction.md),
[ADR-0082 (structural linearity)](../decisions/0082-linearity-is-structural.md),
[ADR-0116 (map literal collisions)](../decisions/0116-map-literal-collisions-are-explicit-abandonment.md),
[ADR-0134 (systems numerics)](../decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md),
[ADR-0157 (numeric domains)](../decisions/0157-numeric-domains-preserve-their-values.md), and
[ADR-0165 (`List.any`)](../decisions/0165-list-any-stops-at-the-first-match.md).

## Built-in scalar types

| Type | Definition |
| --- | --- |
| `Int` | 64-bit signed integer, also spelled `Int64`. **Overflow panics in every build mode.** Division or modulo by zero panics. Division truncates toward zero; `%` takes the dividend's sign (`-7 / 2 == -3`, `-7 % 2 == -1`). |
| `Int8`, `Int16`, `Int32`, `Int128` | Signed two's-complement integers of that many bits, with the same arithmetic rules as `Int`. |
| `Uint8`, `Uint16`, `Uint32`, `Uint64`, `Uint128` | Unsigned integers of that many bits, with the same arithmetic rules; `Byte` is another spelling of `Uint8`. |
| `Float` | A finite IEEE 754 binary64 value. An operation that would produce NaN or an infinity panics; division or modulo by zero has the same panic as `Int`. Equality and ordering are numeric: `-0.0 == 0.0`, and neither zero is less than the other. The sign remains observable through `Show`. Float remains excluded from map keys. |
| `Float32`, `Float64` | Raw IEEE 754 binary32 and binary64 values, including both infinities, both zeros, and NaNs with their payloads. |
| `Bool` | `true` / `false`. Conditions must be `Bool`; no truthiness. |
| `String` | Immutable UTF-8 text with value semantics. Always interpolating ([chapter 8](08-strings.md)). |
| `Bytes` | Contiguous binary data with value semantics, indexed by `Byte`. It is not text and carries no encoding ([Bytes](#bytes)). |

`Int64` and `Byte` are spellings, not types: `Int64` is `Int` and `Byte` is `Uint8`, in a
signature, a diagnostic, and an overload alike. There is no implicit numeric conversion:
no two numeric types mix silently (`1 + 2.0` is a compile error; write `Float(1) + 2.0` or
`1 + Int(2.0)`), and a `Uint8` never widens to `Int` by itself.

Because `Int` and `Float` never mix, they never *print* alike either: `Show` for `Float` is the shortest
decimal text that parses back to the same value, and always contains a decimal point or an
exponent. Thus `"{2.0}"` is `2.0`, never `2`, while a large magnitude is `1e300` rather
than three hundred digits. A format spec overrides this rendering, so `"{2.0:.0}"` is `2`,
because that is what it asked for.

```wzi
print("{2.0} {-0.0} {1.0 / 3.0} {1e300}")    // 2.0 -0.0 0.3333333333333333 1e300
print("{2.0:.0} {2.0:.2}")                   // 2 2.00
```

`Ord` agrees with `Eq`: two Float values compare equal exactly when `==` says they are
equal. Stable sorting preserves the input order of `-0.0` and `0.0` ties; `min` and `max`
return their first argument on a tie.

On `Float`, `1.0 / 0.0` and `0.0 / 0.0` panic with `division by zero`; arithmetic overflow
panics with `Float overflow`; `sqrt` panics when its argument is negative. None of
these operations constructs a non-finite Float first.

### Integer literals take their type from context

An integer literal is an exact number until its context selects its type: an annotation,
a parameter or field type, a function's result type, the other operand of an operator or
comparison chain, or the expected type of a constructor or generic function call, so
`Some(5)` written where an `Option<Uint8>` is expected holds a `Uint8`, and so do
`Option.Some(5)`, `Pair(first: 5, second: 6)` as a `Pair<Uint8>`, and `same(5)` for
`fn same<T>(value: T) -> T` where a `Uint8` is expected. A call written as a method,
`x.f(5)`, or resolved among overloads gives its literal arguments the same contexts
from the function it selects; overload resolution chooses with a literal first argument
at its default type and the selected function then types it. A receiver that is a
numeric literal or a list of them takes its domain from the first parameter of the one
function of that name it can reach, so `[0x89, 0x50].to_bytes()` is a list of `Byte`,
and `[1, 256].to_bytes()` is `int-literal-range`; when more than one function could
take the receiver, it keeps its default type.
A literal with no such context is an `Int`. The value must fit the type it gets, or the
literal is `int-literal-range`; a `-` written flush against the digits is part of the
literal, so `-128` is the smallest `Int8`. Parentheses pass the context on to the literal
inside them but end what the `-` is part of: `-(5)` is an `Int8` where one is expected,
and `-(128)` is out of its range. There are no type suffixes. Integer literals are
decimal, `0x` hexadecimal, or `0b` binary, with `_` separators ([chapter 1](01-lexical.md)).

```wzi
let mask: Byte = 0x0f            // Uint8
let low: Int8 = -128             // the smallest Int8
let top: Uint128 = 340282366920938463463374607431768211455
let count = 255                  // Int: no context
let flags = mask & 0xf0          // Uint8: the other operand
```

A float literal is a `Float`, or a `Float32` or `Float64` when its context is one; it is
rounded once, into that width, and a literal outside the finite range of its width is
`float-literal-range`. An integer literal is never a float: `let x: Float32 = 1` is a type
mismatch, exactly as it is for `Float`.

### Integer arithmetic and bits

`+ - * / %` and unary `-` panic on overflow at every width, and `-` applies only to signed
integers and floats. `&`, `|`, `^`, prefix `~`, `<<` and `>>` work on the two's-complement
pattern of any integer type, including `Int`. A shift count is an `Int`, the result has the
type of the shifted value, bits shifted past the width are discarded, and `>>` fills with
the sign bit on a signed type and with zero on an unsigned one. A count that is negative,
or not less than the width, panics: `1 << 64` on an `Int` panics with
`shift count 64 is outside 0..63`, and `b << 8` on a `Uint8` with
`shift count 8 is outside 0..7`. Precedence is in
[chapter 4](04-expressions-and-control-flow.md). `x.count_ones()` is the number of set bits
in that pattern, as an `Int`: `Int8(-1).count_ones()` is 8.

### Conversions are explicit and checked

A conversion is written with the name of the type it produces, and it panics when that
type cannot hold the value, without narrowing the value first. Its `checked_` partner
answers `None` instead, so the pair follows the rule below.

| Conversion | Panics when | Answers |
| --- | --- | --- |
| `Int8(x)` ... `Uint128(x)`, `Int(x)` from any other integer type | the value is outside the target | `x.checked_int8()` ... `x.checked_uint128()`, `x.checked_int()` |
| the same, from a `Float` | the value truncated toward zero is outside the target | the same names |
| `Float(x)` from any integer type | never: it rounds to the nearest binary64 value | |
| `Float(x)` from `Float32` or `Float64` | the value is an infinity or a NaN | `x.checked_float()` |
| `Float32(x)`, `Float64(x)` from `Float` or the other raw width | never: it rounds to nearest, and a NaN becomes the canonical NaN | |

The panic names the value and both types: `Uint16 value 300 does not fit in Uint8`. There
is one spelling per conversion: the aliases `Int64` and `Byte` are type names, and the
conversions are `Int(x)` and `Uint8(x)`. An integer converts to a raw float through
`Float`: `Float32(Float(n))`.

### Raw floats

`Float32` and `Float64` carry every bit through assignment, storage, parameters, results,
and `from_bits` and `to_bits`, including signed zero and NaN payloads. Arithmetic is IEEE
754 in the value's own width, with no panics: on raw floats `1.0 / 0.0` is an infinity and
`0.0 / 0.0` a NaN. A NaN result of arithmetic, which includes unary `-` and a conversion between widths,
is the positive quiet NaN: `0x7fc00000` for `Float32` and `0x7ff8000000000000` for
`Float64`. Only transport keeps a payload.

These functions are in `std.num`, so a program that uses them writes `import std.num`
([ADR-0175](../decisions/0175-five-cuts-give-each-job-one-spelling.md)):

| Function | Does |
| --- | --- |
| `num.to_bits(x)` | the bits, as a `Uint32` for `Float32` and a `Uint64` for `Float64` |
| `num.from_bits(bits)` | a `Float32` from a `Uint32`, a `Float64` from a `Uint64`, every bit kept |
| `num.total_key(x)` | an `Int32` or `Int` whose order is IEEE 754 `totalOrder`: negative NaNs, negative infinity, the negative numbers, `-0.0`, `0.0`, the positive numbers, positive infinity, positive NaNs |

A raw float has no `Eq`, `Ord`, or `Hash` ([chapter 10](10-traits.md)): IEEE comparison is
not an equivalence and not a total order. Bitwise identity is `num.to_bits(a) == num.to_bits(b)`,
and a sort is `sort_by_key(&xs, fn(x: Float32) -> Int32 { num.total_key(x) })`. `Show` writes
a finite value as the shortest decimal that reads back to the same bits in its own width,
always with a point or an exponent, an infinity as `inf` or `-inf`, and a NaN as `nan(`
its whole bit pattern in hexadecimal `)`: `nan(0x7fc00001)`.

## Arithmetic that answers

Every numeric operation that panics on a value has a `checked_` partner that returns
`Option` instead ([ADR-0090](../decisions/0090-integer-arithmetic-answers-on-request.md)).
An integer operation that can overflow its type also has a `wrapping_` partner, which
answers the result modulo the width, and a `saturating_` partner, which answers the nearer
bound. Those two families are in `std.num` and are called `num.wrapping_add(a, b)`
([ADR-0175](../decisions/0175-five-cuts-give-each-job-one-spelling.md)). The rule is complete, so there is no list of exceptions:

| Panics | Answers | Wraps | Saturates |
| --- | --- | --- | --- |
| `a + b`, `a - b`, `a * b` | `a.checked_add(b)`, `a.checked_sub(b)`, `a.checked_mul(b)` | `wrapping_add`, `wrapping_sub`, `wrapping_mul` | `saturating_add`, `saturating_sub`, `saturating_mul` |
| `a / b` | `a.checked_div(b)` | `wrapping_div` | `saturating_div` |
| `a % b` | `a.checked_rem(b)` | | |
| `-a`, `a.abs()` | `a.checked_neg()`, `a.checked_abs()` | `wrapping_neg`, `wrapping_abs` | `saturating_neg`, `saturating_abs` |
| `n << k`, `n >> k` | `n.checked_shl(k)`, `n.checked_shr(k)` | | |
| `pow(b, n)` | `b.checked_pow(n)` | `wrapping_pow` | `saturating_pow` |
| `x.sqrt()` | `x.checked_sqrt()` | | |
| `Uint8(x)` and the other conversions | `x.checked_uint8()` and the others | | |

`pow(base, exponent)` is `base` multiplied by itself `exponent` times on `Int`, so `pow(b, 0)`
is `1`. It panics where the multiplications overflow, as `*` does. `checked_pow` answers `None`
there, `wrapping_pow` answers the product modulo the width and `saturating_pow` the nearer
bound. The exponent is a `Uint32`, so a negative power cannot be written and `pow(2, -1)` is a
type error. The `pow` family exists on `Int` only.

The integer forms exist at every integer type, `Int` included. `wrapping_div`,
`saturating_div`, and the negation and absolute-value forms exist on signed types only,
because an unsigned quotient cannot overflow and an unsigned value has no negation; `%`
and the shifts have no wrapping or saturating form, because a remainder cannot overflow
and a shift already discards the bits that leave the width. A zero divisor has no answer
in any family: `wrapping_div` and `saturating_div` panic on it as `/` does.
`checked_add`, `checked_sub`, `checked_mul`, `checked_div` and `checked_rem` also have a
`Float` form, and `checked_sqrt` is `Float` only.

`None` means the operation has no answer of that type: a result outside the type, a
division or remainder by zero, a shift count outside the width, a square root of a
negative, a `Float` result that is not a real number, or a value the target of a
conversion cannot hold. On every input where the panicking form returns, the two agree.
`MIN % -1` is `0`, which every signed type holds, so it neither panics nor answers `None`;
`MIN / -1` overflows, so `wrapping_div` answers `MIN` and `saturating_div` answers `MAX`.

```wzi
fn fold(a: Int, b: Int) -> Result<Int, String> {
    match a.checked_add(b) {
        Some(sum) => Ok(sum)
        None => Err("sum does not fit in Int")
    }
}
```

Reach for a `checked_` form when the numbers come from somewhere the program does not
control: a parsed file, a network message, a user's expression. Arithmetic on numbers the
program computed itself stays plain, because an overflow there is a bug and
[chapter 7](07-errors.md) says a bug panics.

## What a panic says

A primitive that panics says why in one line, naming the domain by its type name (`Int`,
`Int8` ... `Uint128`) and the value where there is one:

| Panic | Message |
| --- | --- |
| `+`, `-`, `*` or `/` overflows | ``Int overflow in `+` `` (the type, then the operator as written) |
| unary `-` overflows | `Int8 overflow in negation` |
| `abs` overflows | ``Int overflow in `abs` `` |
| a zero divisor of `/`, or of `wrapping_div` and `saturating_div` | `division by zero` |
| a zero divisor of `%` | `modulo by zero` |
| a shift count outside the width | `shift count 64 is outside 0..63` |
| a conversion the target cannot hold | `Uint16 value 300 does not fit in Uint8` |
| `xs[i]` or `xs[i] = v` outside the list or the `Bytes` | `index 5 is out of bounds (length 3)` |
| `xs[r]` or `xs[r] = v` with `r` not inside the list or the `Bytes` | `slice 3..1 is out of bounds (length 3)` (`..=` for an inclusive range), the length in elements or bytes |
| `xs.swap(i, j)` outside the list | `swap(0, 4) is out of bounds (length 3)` |
| `m[k]` used as a place when `k` is absent | `no value for this key` |
| `text.slice(r)` outside the text | `slice 1..9 is out of bounds (length 3)` (`..=` for an inclusive range), the length in characters |
| `text.byte_slice(r)` outside the text | `slice 1..9 is out of bounds (length 3)`, the length in UTF-8 bytes |
| `text.byte_slice(r)` with a bound inside a character | `byte_slice 1..2 splits a character` (`..=` for an inclusive range) |
| `io.read_bytes(n)` with `n < 0` | `read_bytes count -1 is negative` (`read_until` for `io.read_until(byte, n)`) |
| `io.read_line()`, `io.read_bytes(n)` or `io.read_until(byte, n)` when the host cannot read standard input | `read from standard input failed` |
| a write to standard output (`print`, `io.write`, `io.write_bytes`, `io.flush`) the host cannot make | `write to standard output failed` |
| a write to standard error (`io.eprint`) the host cannot make | `write to standard error failed` |
| `code_point` on text that is not one character | `code_point expects one character, found 2` |
| `Float` arithmetic with no finite result | ``Float overflow in `*` `` |
| `sqrt` of a negative | `sqrt has no real result for -1.0` |
| a conversion from `Float` the target cannot hold | `Float value 1e300 does not fit in Int` |
| `unwrap` on `None` | `unwrap on None` |
| `unwrap` on `Err(e)` | `unwrap on Err(...)`, with `e` shown as it shows inside a value, so a string is quoted |
| `split` with an empty separator | `split separator must not be empty` |
| `repeat` with a negative count | `repeat count -1 is negative` |
| `filled(count, value)` with a negative count | `filled count -1 is negative` |
| `date.days_in_month`, `date.weekday` or `date.to_unix` with a month outside `1..=12` | `month 13 is not in 1..=12` |
| `date.weekday` or `date.to_unix` with a day its month does not have | `day 29 is not in 1..=28`, the month's length |
| `date.to_unix` with an hour, minute or second outside the day | `hour 24 is not in 0..=23`, the field |
| `random.int(low, high)` or `secrets.int(low, high)` with `low > high` | `random.int(6, 1) has its low bound above its high bound` (the function as called) |
| `exit(n)` outside `0..=255` | `invalid exit code 256` |
| `channel(n)` with a negative capacity | `channel capacity -1 is negative` |
| `send` on a closed channel | `sent on a closed channel` |
| `join` of a handle whose scope has exited | `joined a task after the scope that started it exited` |
| `join` of a handle its failed scope cancelled, reached through a function value | `joined a task that its scope cancelled` |
| every task blocked ([chapter 11](11-concurrency.md#channelt)) | `every task is blocked: the program cannot make progress` |

A panic over standard input or output never carries the host's own message, which differs
by host. When the reader of standard output or error has gone, the write fails this way: the
program's cleanup runs as for any panic, and `wzi run`, `wizrun` and a built executable then end
with status 141 and report nothing, even when the program supervised the failure. The flush at the end of a run is such a write: when it fails, a run that
had succeeded fails with the standard-output message and status 1, or ends with 141 when the
reader has gone.

## No null

No reference is implicitly nullable. Absence is `T?` (the canonical spelling of
`Option<T>`), and failure is `Result<T, E>`, both ordinary enums (below).

## Structs

```wzi
struct User {
    id: Int
    name: String
}

let u = User(id: 1, name: "Ada")
print(u.name)
```

Construction is **labeled call syntax** ([ADR-0017](../decisions/0017-call-syntax-constructors.md),
[ADR-0050](../decisions/0050-construction-and-patterns.md)). Every field must be supplied,
and an explicit label must match its field. A bare value name is shorthand for the same
field label: `User(id, name)` means `User(id: id, name: name)`. The constructor is a
first-class structural function value (`xs.map(Wrap)` works). A call through a stored
`fn(...) -> User` value is positional and exact-arity; required labels and shorthand
belong to a direct constructor call ([ADR-0079](../decisions/0079-one-explicit-type-application.md)).
Declarations keep braces; braces in
expressions mean exactly one thing, blocks, so `if p { }` is never ambiguous. Field
access is `.`. Structs are values ([chapter 2](02-bindings-and-mutation.md)).

A struct update `Type(..base, field: replacement)` builds a copy of `base` with some fields
replaced ([ADR-0156](../decisions/0156-struct-updates-start-with-the-base.md)):

```wzi
let renamed = User(..u, name: "Grace")
```

The base is the first argument and is written once (`update-base`); it is evaluated first,
then the replacements left to right. The base has the constructed type, generic arguments
included, and each replacement uses the construction label rules: an explicit label or the
bare-name shorthand, no unknown or repeated field. `..base` in any call that is not a
struct construction is `update-target`, and a struct and a variant sharing a name resolve
to the struct. Opacity seals an update outside the defining module exactly as it seals
construction. The base is used by value: it moves whole when it is linear, so a partially
moved base is `use-after-move`, and replacing a linear field the base still holds is
`resource-overwritten` ([chapter 12](12-resources.md)). The result never aliases the base;
when nothing else holds the base's storage, the update writes into it in place, which
`wzi explain-memory` reports and nothing else can observe.

A field may name the key a format writes it under, its *external name*, with
`as "key"` after its type ([ADR-0027](../decisions/0027-serialization.md)):

```wzi
struct User {
    id: Int
    name: String as "user_name"
}
```

The external name is a plain string with at least one character (`external-name`), and
a field without one is written under its own name. Two fields of one struct, or two
labels of one variant, written under the same external name are
`duplicate-external-name`. Nothing in the language reads an external name except a
format: derived JSON ([chapter 10](10-traits.md#derived-json)) writes and reads `name`
as `"user_name"`, and code still calls the field `name`.

An `opaque` modifier on a struct, enum, or resource seals its construction and
representation outside the defining module while leaving a `pub opaque` type usable in
public signatures. The defining module retains the transparent operations. See
[chapter 9](09-modules.md). The compiler enforces the sealed construction, pattern,
visibility, and public trait boundary.

## Enums (sum types)

```wzi
enum Shape {
    Circle(Float)
    Rect(Float, Float)
    Empty
}

let s = Shape.Circle(2.0)
```

A variant carries positional payloads, labeled fields, or nothing
([ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)). A labeled
variant labels every value; mixing the two styles in one variant is
`mixed-payload-labels`:

```wzi
enum AppError {
    NotFound(path: String)
    InvalidConfig(path: String, reason: String)
    Cancelled
}

let e = AppError.InvalidConfig(reason: "no port", path: "app.toml")
```

A labeled variant is constructed by the struct rules: every field is supplied once, by its
label or by the bare-name shorthand (`NotFound(path)` is `NotFound(path: path)`), in any
order, evaluated in the order written. Its first-class constructor has the positional
structural type `fn(String, String) -> AppError`, so a call through a stored constructor
value is positional, like a struct constructor's. Derived traits compare and hash the
payload in declaration order, and `Show` prints the labels:
`InvalidConfig(path: "app.toml", reason: "no port")`. A label takes an external name
with `as "key"` exactly as a struct field does.

A variant declared in the current module,
in the prelude, or in an enum imported by name may be bare in expressions and patterns
([ADR-0093](../decisions/0093-an-import-may-name-a-type.md)); a variant reached only
through a module binding stays qualified.
A payload-bearing variant is a first-class constructor, while a payload-free variant is a
value and is never called: `Empty`, not `Empty()`
([ADR-0050](../decisions/0050-construction-and-patterns.md),
[ADR-0076](../decisions/0076-nullary-variants-are-values-not-calls.md)). Qualification such
as `Shape.Circle(2.0)` always works.

Two in-scope enums that expose the same bare variant make every bare use
`ambiguous-variant`, even under an expected type; qualification is the only selection.
A variant never takes the name of a built-in conversion or constructor, `Int`, `Float`,
the sized numbers, `List`, `Map`, `Set`, `Deque`, `Heap` and `Bytes`: those calls have no
qualified spelling, so a bare variant would silently take `Int(x)` in its module and in
every module that imports its enum. The declaration is `reserved-variant-name`
([ADR-0221](../decisions/0221-a-variant-never-takes-a-built-in-call.md)). A type name with
no such call stays available, as in `json.Value.Bool`.
When one struct and one variant share a name, explicit field labels or shorthand select
the struct even when the variant is labeled, qualification selects the variant, `Name()` selects a zero-field struct, and
a positional payload call selects the variant when the struct shape rejects it. A bare
constructor value needs an already-known compatible type when both meanings remain.

## Recursive types

A type may refer to itself, as long as the recursion can stop:

```wzi
struct Tree {
    value: Int
    kids: List<Tree>
}

enum Chain {
    End
    Link(Int, Chain)
}
```

`List`, `Map`, `Set`, `Deque`, `Option` and a variant with no recursive payload all give the
recursion somewhere to bottom out. A type that leads back to itself with no way
out holds no values at all, and is rejected where it is declared
(`unconstructible-type`):

```wzi
struct Node {
    next: Node        // building a Node needs a Node
}

enum Loop {
    More(Loop)        // every variant needs a Loop
    Also(Loop)
}
```

This is a question about values, not about size: every struct and enum is one
pointer wide whatever it holds. A generic wrapper carries the recursion like any
other field, so `struct A { b: Box<A> }` is rejected when `Box<T>` holds a `T`,
and accepted when it can be empty.

An uninhabited type that does *not* recurse, an empty `enum` or a struct
holding one, is a deliberate thing and is left alone.

## Generics (restricted)

Structs, enums, and functions may take type parameters. A struct's or an enum's parameter
takes any type, and its structure decides whether the whole is linear
([chapter 12](12-resources.md)). A function's parameter is copyable: `<T>` admits only types
that can be duplicated, and `<resource T>` admits every type, its body moving each value
once. A bound asks for more: `<T: Ord>`, `<K: Hash, V>`, `<T: Show + Eq>`
([chapter 10](10-traits.md#copyable-and-resource-parameters)).

```wzi
struct Pair<A, B> {
    first: A
    second: B
}

fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {
    Pair(first: p.second, second: p.first)
}
```

Type arguments are inferred at ordinary call sites. When inference has no answer, a call
may supply all of them explicitly: `callee<T1, ..., Tn>(arguments...)`
([ADR-0079](../decisions/0079-one-explicit-type-application.md)). This is one call form for
generic functions, struct and payload-variant constructors, and compiler-provided generic
callables. It is never a partially specialized value, and supplying only some arguments is
an error. `List<T>()`, `Map<K, V>()`, `Set<T>()`, `Deque<T>()`, and `Heap<T>()` are
ordinary zero-argument uses of that form.

The parser, formatter, checker and both engines implement this one call form. The five
collection names are ordinary generic builtins; the expression grammar does not recognize
them specially.

## `T?`, `Option`, and `Result`

Defined in the prelude as ordinary generic enums, not compiler magic:

```wzi
enum Option<T> {
    Some(T)
    None
}

enum Result<T, E> {
    Ok(T)
    Err(E)
}
```

The prelude re-exports `Some`, `None`, `Ok`, `Err` unqualified. See
[chapter 7](07-errors.md) for `try`.

`T?` and `Option<T>` name exactly the same type. `Option<T>` remains legal input, but
`wzi fmt` writes the suffix when it is unambiguous:

```wzi no-parse
fn find(id: Int) -> User?
let rows: List<Row?> = []
```

`T??` cannot mean a nested optional because it is already the or-else token. Write the
outer layer explicitly as `Option<T?>`. An optional function value likewise stays
`Option<fn(A) -> B>`: `fn(A) -> B?` means a function returning an optional `B`.

Two operators make `Option` pleasant everywhere
([ADR-0022](../decisions/0022-shortcuts.md)):

```wzi
let n = counts[word] ?? 0                 // ?? : unwrap Some, or evaluate the default
let name = user?.nickname ?? "anonymous"  // ?. : None short-circuits the chain
let len = maybe_line?.trim()?.chars()?.len() // Int?; character count; UFCS works through ?.
```

`a ?? b` requires `a: Option<T>` and `b: T`, yields `T`, and evaluates `b` only when
needed. `expr?.f(...)` requires `expr: Option<T>` and yields `Option` of the result;
when the accessed member is itself an `Option` (like `nickname` above), the chain
**flattens**, which is Swift's rule, so `?.` never produces `Option<Option<T>>`. Neither
operator works on `Result`; failure handling belongs to `try`
([chapter 7](07-errors.md)).

## Collections

- `List<T>`: growable random-access array (a "vector" in C++/Rust terms), with value
  semantics. There is no fixed-size array type; it is
  [deferred from active scope](../../ROADMAP.md#roadmap-subtraction)
  ([ADR-0022](../decisions/0022-shortcuts.md)).
  Literal: `[1, 2, 3]`; empty `[]` (needs
  an inferable or annotated element type). Indexing `xs[i]` panics on out-of-bounds, and
  `xs[i] = v` assigns in place (list must be `var`; panics on out-of-bounds);
  `xs.get(i)` returns `T?`. `List<T>()` constructs an empty list without needing an
  expected type; `[]` remains legal when context supplies `T`. Core functions
  (dot-callable via UFCS): `push`, `pop` (→ `T?`), `len`, `contains`, `map`, `filter`,
  `swap(i, j)`, `sort()` (on `List<T: Ord>`), `sort_by_key(f)`, `sorted()` (the same order
  as a value), `concat(ys)`, `index_of(v)` (→ `Int?`), `insertion_point(v)`, `min()` and
  `max()` (→ `T?`), `last()` (→ `T?`), `reversed()` (the elements back to front, as a
  value), `remove(i)` (takes the element at `i` out of the `var` list, moves every later
  element down one place and answers the element; an `i` outside the list panics as
  indexing does), `truncate(n)` (shortens the `var` list to its first `n` elements,
  abandoning the rest back to front as the list's own cleanup would, so a removed resource
  is closed; an `n` at or past the length changes nothing and a negative `n` panics),
  `extend(ys)` (pushes every element of `ys` onto the `var` list in order; `ys` is taken by
  value, so a named list of copyable elements is copied and a list of resources moves),
  `to_set()`, `count(f)` (how many elements `f` accepts), `all(f)` (whether `f`
  accepts every element, stopping at the first it refuses, and `true` for an empty list),
  `any(f)` (whether `f` accepts an element, stopping at the first it accepts, and `false`
  for an empty list),
  on `List<Int>`: `sum()`, and on `List<String>`: `join(sep)`.
  `any` takes copyable elements, visits them from left to right, and calls no predicate
  after a match. It is an ordinary by-value prelude function; callback effects,
  suspension and failures follow ordinary calls, including effects inferred when the
  list is empty.
  `map(f)` takes copyable elements, and its callback may return a resource, so
  `paths.map(open)` builds a list of handles; a list of resources is consumed with `for`.
  `filled(count: n, value: v)` builds a list of `n` copies, and a negative `n` panics
  ([ADR-0094](../decisions/0094-the-evidence-gated-collection-surface-lands.md)), and
  `insertion_point` is the first index at which a value could be inserted keeping a sorted
  list sorted, so membership is `xs.get(at) == Some(value)` and every binary search is
  built from it.
- **List slices**: `xs[range]` accepts any `Range` value; `a..b` and `a..=b` are
  ordinary inline cases. A
  slice is a **value** that shares the
  underlying buffer, so taking a slice is O(1) (a reference-count bump), and mutating a
  shared slice copies-on-write like any value. Write-back is `xs[a..b] = seg` or an
  inout path (`sort(&xs[2..8])`). A slice that outlives its source simply keeps the
  buffer alive; there are no dangling views and no lifetime annotations. A list whose elements may
  be linear, such as a `List<T>` under `<resource T>`, cannot be sliced (`linear-slice`), so a
  slice is O(1) wherever it is allowed. String slicing is named and uses explicit character
  or byte units ([chapter 8](08-strings.md)).
- `Map<K, V>`: hash map, value semantics. Non-empty literal: `["a": 1, "b": 2]`;
  `Map<K, V>()` constructs an empty map, and it is the only way to write one: a literal
  with no entries names neither the collection nor its key and value types. An entry
  written without a key is `map-entry-needs-a-key`. `Show` renders an empty map as `[:]`,
  which is the `["a": 1]` form with nothing in it; a rendering is not a construction, and
  this one deliberately is not writable.
  Literal pairs are evaluated and inserted in written order. A later equal key replaces
  the stored key and value while retaining the first insertion position. Replaced linear
  values are closed after every literal operand has evaluated, newest replacement first;
  if that cleanup fails, the still-pending map is closed before the failure propagates.
  `m[k]` returns `V?`; `m[k] = v` inserts/updates (map must be `var`). A present entry
  is also a place, so `m[k].push(v)` updates it in place and panics when the key is
  absent. A write through a key equal to a stored one, directly or through a place such
  as `m[k].v = x`, stores the written key and retains the entry's insertion position,
  as a later equal key does in a literal. `m.insert_if_absent(k, v)` stores `v` only when `k` is absent and leaves a
  present entry untouched, so a grouped update is `groups.insert_if_absent(key, [])`
  followed by `groups[key].push(word)`. It requires `V: Copy`, because a present key
  would otherwise abandon the unused `v`. Core
  methods: `len`, `contains_key`, `remove` (amortized O(1),
  [ADR-0095](../decisions/0095-removing-a-map-entry-is-constant-time.md)), `keys`,
  `values`, and `first_entry()` (→ the oldest
  entry as `(K, V)?`, also amortized O(1),
  [ADR-0097](../decisions/0097-the-ordered-containers-share-one-representation.md)).
  **Iteration order is insertion order, guaranteed on every backend**: updating an
  existing key keeps its position; removing and reinserting moves it to the end. (The
  only order that is identical across interpreter/VM/Wasm/native by construction and
  reproducible in tests; see [research](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/runtime.md).)
- `Set<T>`: insertion-ordered hash set whose element type must have `Hash`, constructed
  empty as `Set<T>()`.
  `add(value)` mutates and returns `()`; `remove(value)` returns whether an element was
  removed; `contains`, `len`, `union`, `intersect`, and `difference` are pure queries.
  Iteration follows insertion order, and `to_list()` is the members as a list in that order.
  `union` keeps the left set's order and appends unseen
  right elements; `intersect` and `difference` retain the left set's order. Adding an
  existing element does not move it; removing and reinserting moves it to the end.
  `add`, `remove` and `contains` are amortized O(1)
  ([ADR-0097](../decisions/0097-the-ordered-containers-share-one-representation.md)).
  A `Map` and a `Set` both hold a removed entry's slot until the next compaction, so one
  that has removed most of its entries occupies about twice what its live entries need.
  **A collection used as a key costs more than a scalar one.** A `Map` or `Set` key is
  canonicalized so that equal content hashes and compares equal whatever order it was
  built in or removed from, and that canonical form is a sort of its entries, whose
  comparisons walk nested keys structurally. Keying by a `k`-entry collection is therefore
  `k log k` comparisons of subkey-sized work, paid on each insert and lookup, and nested
  collections multiply it at every level. Keying by a scalar, a string, or a small tuple
  does not pay it. This is a cost, not a surprise about semantics: the answer is the same
  either way.
  A removed key is released immediately and `Map.remove` returns the value; the tombstone
  retains neither.
- `Deque<T>`: double-ended queue with amortized O(1) `push_front`, `push_back`,
  `pop_front`, and `pop_back`, constructed empty as `Deque<T>()`. The pushes mutate and
  return `()`; the pops return `T?`. `front()` and `back()` inspect without mutation and
  return `T?`; `len()` reports the number of elements. `pop_front_while(f)` and
  `pop_back_while(f)` remove from that end while `f` accepts the element there, call `f`
  once per element they examine, stop at the first element `f` refuses or at an empty
  deque, and return `()`, so a monotonic-queue drain is one statement. Iteration is front
  to back. A deque has value semantics, not channel-like shared identity.
- `Heap<T: Ord>`: a **min-heap** priority queue, constructed empty as `Heap<T>()`
  ([ADR-0094](../decisions/0094-the-evidence-gated-collection-surface-lands.md)).
  `push(value)` mutates and returns `()`; `pop()` removes and returns the smallest as
  `T?`; `peek()` reads it without removing; `len()` counts. A **max-heap is
  `Heap<Desc<T>>`**, because `Desc` already reverses a derived order
  ([chapter 10](10-traits.md)), and `inner()` takes the value back out of a `Desc`:

  ```wzi
  fn largest(values: List<Int>) -> Int? {
      var heap = Heap<Desc<Int>>()
      for value in values {
          heap.push(Desc(value))
      }
      heap.pop()?.inner()
  }
  ```

  A heap has one observable order and it is the order things leave it in, so it is **not
  iterable**: `for x in h` is `not-iterable` rather than an order the type does not have,
  and `Show` renders it in pop order. Equality is the multiset it holds, not the array
  underneath, exactly as a `Set`'s is not its insertion vector. A heap derives no `Ord` and
  no `Hash`, so it is neither sorted nor used as a map key or set element.

- `Arena<T>` and `Graph<N, E>`: owned graph domains, constructed empty as `Arena<T>()` or
  `Arena<T>(tag: 7)` and `Graph<N, E>()`
  ([ADR-0206](../decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md),
  which fixes the laws). `a.insert(v)` issues a `Handle<T>`, a sealed tag, slot and
  generation; `a[h]` reads and writes the value as `xs[i]` does, and panics on a stale handle;
  `get`, `contains` and `remove` answer `None`, `false` and `None` for one. A graph adds nodes
  (`add_node`, `remove_node`, which hands back the incident links' payloads) and links
  (`connect`, `disconnect`, `source`, `target`, `outgoing`, `incoming`), with `g[n]` and
  `g[l]` as places. A domain is `Copy`, `Eq`, `Hash`, `Data` and `Transfer` exactly when its
  payloads are, has `Show` when they do (`Arena(tag: 0, [0@2: "next", 1@3: vacant, 2: retired])`),
  and has no `Ord` and no JSON encoding of its own. `a.snapshot()` turns a domain into plain
  public records (`ArenaSnapshot<T>` of `SlotSnapshot<T>`, `GraphSnapshot<N, E>` with
  `LinkSnapshot<E>`, whose live links name their node slots), which `std.json` encodes, and
  `saved.restore()` reads one back as `Result<Arena<T>, String>`, refusing a malformed one
  with a path such as `slots[1]: a vacant slot is at generation 1`.

Map keys are any type with a derived `Hash` ([chapter 10](10-traits.md)): every integer
type, `String`, `Bytes`, `Bool`, `Range`, unit and tuples, lists, deques, sets, structs,
enums, and maps composed of hashable values. Set elements follow the same rule. That mechanically
excludes `Float`, `Float32`, `Float64`, and anything containing one. That boundary is deliberately conservative: numeric equality is
not automatically an application's key identity, so callers choose and normalize an `Int`
or `String` key explicitly.

## Bytes

`Bytes` is contiguous binary data with value semantics
([ADR-0134](../decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)). Its
elements are `Byte` values, so no element can fall outside one octet. It is not text: a
`String` becomes `Bytes` only through `encode_utf8`, and `Bytes` becomes a `String` only
through the checked `decode_utf8`.

- Construction: `Bytes()` is empty; `to_bytes(list)` holds the elements of a
  `List<Byte>` in order, so `[0x89, 0x50].to_bytes()` writes a byte vector as a list
  literal whose elements take the `Byte` domain from the parameter; `push(byte)` appends
  one `Byte`; `pop()` removes the last one and returns it (`None` when empty);
  `truncate(length)` keeps the first `length`; `extend(more)` appends the bytes of `more` in place, so
  `out.extend(data[a..b])` copies a range onto the end; `a.concat(b)`
  returns the bytes of `a` followed by those of `b`; `text.encode_utf8()` is the UTF-8
  encoding of a `String`, so `text.encode_utf8().len() == text.byte_count()`.
- Access: `len()` counts bytes; `data[i]` is the `Byte` at `i` and panics out of bounds;
  `data.get(i)` returns `Byte?`; `data[i] = v` writes in place (the value must be `var`;
  panics out of bounds); `for byte in data` visits every `Byte` in order.
- Slices: `data[range]` accepts any `Range`, panics when the range is out of bounds, and is
  O(1): the slice is a value that shares the source's storage, exactly as a list slice
  does. `data[a..b] = other` replaces the selected bytes with `other`, whose length may
  differ. A write to storage that another value shares first copies the written value's
  own bytes, so the other value never observes it. A slice that outlives its source keeps
  the whole source storage alive; `wzi explain-memory` names every slice, and the runtime
  counters report the bytes each slice retains beyond its window and the bytes a
  separating write copies ([design/memory.md](../design/memory.md#cost-model)).
- Numbers at an offset are in `std.bytes`
  ([ADR-0175](../decisions/0175-five-cuts-give-each-job-one-spelling.md)):
  `bytes.read_T_E(data, at)` returns `T?`, which is `None` when `at` is negative
  or fewer than the width's bytes follow it; `bytes.write_T_E(&data, at, value)` overwrites
  in place and panics when the bytes do not fit; `bytes.push_T_E(&data, value)` appends.
  `T` is one of `int8`,
  `int16`, `int32`, `int64`, `int128`, `uint16`, `uint32`, `uint64`, `uint128`,
  `float32`, and `float64`, naming the type the operation reads or writes (`int64` is
  `Int`); `E` is `le` for little-endian or `be` for big-endian. A one-byte type has no
  byte order, so it is `read_int8`, `write_int8`, and `push_int8`; a `Byte` itself is
  `data[i]`, `data.get(i)`, `data[i] = v`, and `push(v)`. Signed widths are two's
  complement. `Float32` and `Float64` are written and read as their exact bits, so a NaN
  payload survives.
- UTF-8: `data.decode_utf8()` returns `Result<String, Utf8Error>`. `Utf8Error` is the
  prelude struct `Utf8Error(at: Int)`, whose `at` is the offset where the first invalid or
  incomplete sequence begins. Decoding never replaces a byte.
- Equality and order compare the bytes lexicographically; `Bytes` derives `Hash`, `Show`
  (`Bytes[01 ff 7a]`, every byte as two hex digits), and `Data`, so it crosses tasks by
  value ([chapter 11](11-concurrency.md)).
- Files: `fs.read_bytes(path)` and `fs.write_bytes(path, data)` read and write a whole
  file exactly ([chapter 9](09-modules.md)).
- Portable bytecode v1 carries no `Bytes`: a program that computes with them is refused
  with a build error naming the function ([portable bytecode](../design/portable-bytecode.md)).

```wzi
import std.bytes

fn record_length(data: Bytes, at: Int) -> Int {
    match bytes.read_uint32_be(data, at) {
        Some(length) => Int(length)
        None => 0
    }
}

fn patched(data: Bytes) -> Bytes {
    var copy = data             // `data` is unchanged by the writes below
    copy[0] = 0x7f
    bytes.write_uint16_le(&copy, 1, 512)
    copy
}
```

## Concurrency handles

`Task<T>` is what `spawn` returns and `Channel<T>` is what `channel(capacity)` returns
([chapter 11](11-concurrency.md)). Both are ordinary values, so they can be bound, passed,
and collected in a `List`, but neither is `Data` or supports any derived operation
trait, so neither can be interpolated, compared, ordered, used as a map key, sent through
a channel, or returned from a spawned task.

Both constructors require `T: Transfer` ([chapter 10](10-traits.md)). This constrains
what an identity may own, not where the handle may live: `List<Task<Int>>` and
`List<Channel<Int>>` are ordinary values.

`Task<T>` and `Channel<T>` are identity-bearing handles. A task handle observes one
scheduler-owned completion result; a channel is the language's only shared communication
and mutable-identity mechanism, which is how two tasks share anything at all.
Everything else that crosses a task boundary crosses as a value.

## Object model

Wizzy's object model is **structs + enums (+ traits from v0.2)**. There are no classes and
no inheritance; composition and traits carry that weight. This is settled
([ADR-0015](../decisions/0015-object-model.md)), not revisited per-version.

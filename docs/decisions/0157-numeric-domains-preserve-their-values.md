# ADR-0157: Numeric domains preserve their values

- Status: accepted; implemented as G-048 and G-050 on the tree walker, VM and native tier, with 128-bit arithmetic and raw `%` by attributed VM fallback and portable bytecode v1 refusing the domains; the spellings [spec 03](../spec/03-types.md) lists are the frozen surface ([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md))
- Date: 2026-10-10
- Extends: [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md)
- Reaffirms: [ADR-0013](0013-numeric-semantics.md) and [ADR-0058](0058-float-is-total.md)

## Problem

The accepted fixed-width families need literal and bit rules before their representations
can be implemented. Parsing every integer into `Int` first loses unsigned maxima and
the magnitude of a signed minimum before context can select its type. Raw IEEE transport
also needs a distinction between carrying bits and performing arithmetic, whose NaN
payload may otherwise depend on the backend. The owner's M1 plan settles both boundaries.

## Program

[String-to-integer](../../generated/problems/string_to_integer.wzi) exercises signed
boundaries, and [counting bits](../../generated/problems/counting_bits.wzi) supplies the
bit-operator program. These additional boundary declarations are specified M1 syntax;
they are not evidence of current execution:

```wzi no-parse
let minimum: Int128 = -170141183460469231731687303715884105728
let maximum: Uint128 = 340282366920938463463374607431768211455
let byte: Byte = 255
```

## Decision

Integer literal syntax denotes an exact magnitude until contextual numeric typing resolves
it. Unary negation of a literal admits the full signed minimum. An unconstrained integer
literal defaults to `Int`; a value outside that domain without a wider context is an error.
There is no suffix grammar and no implicit conversion between already typed numeric values.
Alias identities remain `Int = Int64` and `Byte = Uint8`. Explicit checked integer
conversions report representability failures without first narrowing the value.
Existing explicit conversions involving finite `Float` retain their established
behavior, including `Float(Int)` rounding to binary64; this record does not redefine
that operation as an exact-representability check.

From tighter to looser, the affected binary precedence levels are addition, shifts, `&`,
`^`, `|`, comparisons. Other existing precedence relationships remain unchanged; prefix
`~` uses unary precedence. Type-argument parsing interprets consecutive generic closers
in their type context, so introducing shift tokens does not break nested generic types.
Negative or out-of-width shift counts fail under ADR-0134. Ordinary arithmetic traps;
checked, wrapping and saturating operations keep their distinct explicit meanings.

Raw `Float32` and `Float64` transport preserves every bit through assignment, storage,
bit conversion and admitted binary boundaries, including signed zero and NaN payloads.
An arithmetic result that is NaN is canonicalized to positive quiet NaN `0x7fc00000`
for `Float32` or `0x7ff8000000000000` for `Float64`. Arithmetic includes width-changing
numeric conversions whose result is NaN; bit construction and bit extraction are transport.
The finite `Float` domain remains unchanged. A raw value must pass checked finite
conversion before derived JSON admits it. No backend silently widens a selected domain.

## Rejected

- Parse literals through signed 64 bits: valid wider values would already be lost.
- Add type suffixes or numeric promotion: each introduces a second way to choose a type
  when annotations and parameter context already provide one.
- Preserve arithmetic NaN payloads opportunistically: results would depend on target
  instructions. Canonical arithmetic preserves a deterministic contract while transport
  retains data-format payloads.

## Interactions

- Memory: scalar representations, constants and artifact versions must admit exact widths.
- Effects and authority: arithmetic stays authority-free.
- Concurrency: numeric values cross tasks by value; bits cannot change at a handoff.
- Tooling: diagnostics name the selected domain; literals and precedence round-trip through
  the formatter and constant evaluator.
- Native and component boundaries: current execution qualifies at M1; actual foreign ABI
  qualification remains G-077/G-078 under ADR-0155.
- Self-hosting: lexing must retain magnitudes without relying on the host's default integer.

## Migration status

M1 before the baseline. Existing accepted `Int` and finite `Float` programs retain their
meaning. The wider domains and bit operators remain unimplemented until their complete
parser, checker, constant, runtime and tooling slices land.

## Acceptance

G-048/G-050 require independently specified boundary results at each width, exact signed
minima and unsigned maxima, contextual/default literals, conversion refusal, overflow
families, shifts, nested generics, precedence and malformed tokens. Constant, tree, VM and
native paths must agree on values, failures and raw bits; native fallback is attributed.
NaN transport and arithmetic are separate tests. Unsupported artifacts refuse explicitly.

## Rationale

Context chooses a literal's domain before representation. This preserves the programmer's
value while keeping one spelling and explicit conversion between established types.
Raw floats serve data transport without weakening finite `Float` or inventing a total
IEEE equality/hash contract.

| Subtraction row | Assessment |
| --- | --- |
| Thesis contribution | Exact value semantics across compiler and runtime representations |
| Real-program demand | Integer parser, bit algorithms and compiler binary artifacts |
| Soundness surface | Specified overflow, conversions and bit preservation |
| Compiler complexity | Contextual literals and explicit scalar domains through existing passes |
| Runtime trusted-base growth | Width operations need validation; no new authority boundary |
| Interaction count | Existing representation, serialization and foreign-boundary intersections |
| Tooling burden | Domains in diagnostics and one operator precedence table |
| Migration cost | New pre-baseline domains; existing finite domains unchanged |
| Deletion alternative | Strings or host integers lose numeric typing or exact range |

The accepted systems programs need exact domains; additional literal spellings do not
make those programs more expressive.

## Revisit if

A retained cross-backend boundary witness contradicts these rules, or an admitted format
requires a distinct arithmetic policy that cannot be expressed by ordinary bit transport
and explicit operations. A backend's convenience alone does not change the language.

# ADR-0159: JSON preserves optional states

- Status: accepted; implemented on the tree walker, VM and native tier: `std.json` loads from the embedded standard-source registry and codecs are derived for the structs and enums of a module that imports it ([ADR-0161](0161-json-encodings-are-derived-where-std-json-is-imported.md), [record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md))
- Date: 2026-10-10
- Amends: [ADR-0027](0027-serialization.md), its optional encoding and numeric admission
- Amended on 2026-12-12 by [ADR-0238](0238-a-none-struct-field-is-left-out-of-derived-json.md): a struct field or labeled payload that is `None` is left out, and an absent key and `null` both read as `None`
- Extends: [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md)

## Problem

Encoding every optional as its payload or `null` maps both `None` and `Some(None)` to
`null`. A parser cannot recover the original `Option<Option<Int>>`. The accepted M1
serializer must also retain wide integers without converting tokens through floating
point, and must not introduce an encoding-mode setting to fix either problem. The
owner's completion plan selects a type-directed optional rule and one encoding per type.

## Program

The [serializer and decoder crucible](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/explicit-interfaces-2026-10-02.md)
must round-trip these distinct values of `Option<Option<Int>>`:

| Value | JSON |
| --- | --- |
| `None` | `null` |
| `Some(None)` | `{"Some":null}` |
| `Some(Some(1))` | `{"Some":1}` |

This table specifies future derived behavior. It is not evidence that `std.json` ships.

## Decision

Each admitted type has one default JSON encoding. `None` encodes as `null`. For
`Option<T>`, `Some(value)` encodes directly as the encoding of `T` when that encoding
cannot produce `null`; otherwise it encodes as `{"Some": payload}`. The decision
depends on the statically selected codec, never on the runtime value or a setting.
Thus `Option<Int>` stays natural JSON, and only ambiguous optional layers are tagged.
Codec nullability is private derivation information, not reflection or a public trait.

Integers preserve their exact mathematical value as number tokens, including admitted
128-bit values. The ordinary parser retains the token until typed decoding performs
range and integrality checks; it never routes integers through `Float`. `Bytes` encodes
as an array of octets. Raw `Float32` and `Float64` do not derive `Json`; callers explicitly
convert finite values to `Float` first. Finite `Float` retains its numeric encoding.

Parsing, writing, escaping and path-aware errors live in ordinary Wizzy `std.json`,
loaded through an embedded standard-source registry. The registry is introduced with
that consumer. The compiler derives private typed codecs through checked ordinary
calls and existing witness machinery, with no public shape reflection or custom codec
configuration system. External field names are consumed when introduced, duplicate
external names are rejected, and structurally nonserializable components remain errors.
ADR-0027's unknown-field and missing-optional-field behavior is unchanged.

## Rejected

- Flatten all optional layers: different admitted values would have the same encoding.
- Tag every optional: ordinary `Option<Int>` would pay for ambiguity it does not have.
- Select natural or tagged encoding at runtime: a mode would become part of every
  producer/consumer agreement and would introduce competing defaults.
- Decode numbers through binary64: wide exact integers would silently change value.

## Interactions

- Memory: recursive and generic codec calls obey ordinary value and cleanup rules.
- Effects and authority: in-memory JSON work has no host authority; I/O stays outside it.
- Concurrency: codecs do not make tasks, channels or resources serializable.
- Tooling: errors name paths and unsupported components; generated calls remain checked
  and attributable without exposing a user configuration language.
- Native and component boundaries: JSON numbers are text values, not a foreign ABI promise.
- Self-hosting: the parser/writer are ordinary library programs that a future Wizzy compiler
  can load using the same standard-source architecture.

## Migration status

M1 before the baseline, beside the interface serializer crucible. Derived JSON and its
standard-source registry remain unimplemented. There is no existing serialized format
to migrate; a later change to this specified default requires the normal ADR process.

## Acceptance

The G-046 serializer/decoder program and M1 JSON stage cover recursive/generic types,
labeled variants, external names, duplicate names, unsupported components, wide numeric
boundaries, bytes, finite conversion and at least three optional layers. Round-trip and
independent expected-document tests coexist: round-trip alone cannot establish encoding.
Unknown fields stay ignored, missing optional fields stay `None`, malformed tags and
numeric overflow return path-aware errors. Abnormal exits use ordinary cleanup tests.

## Rationale

The type is already known at the codec boundary, so it can resolve ambiguity once.
This preserves the natural ordinary representation while retaining every optional state.
Ordinary library source keeps parsing policy out of the runtime trusted base.

| Subtraction row | Assessment |
| --- | --- |
| Thesis contribution | Typed serialization without user reflection or mode configuration |
| Real-program demand | Accepted serializer and decoder interface crucible |
| Soundness surface | Specified round-trip distinction and exact numeric admission |
| Compiler complexity | Private codec derivation and nullability through existing witnesses |
| Runtime trusted-base growth | Parser and writer are checked ordinary source |
| Interaction count | Existing traits, generic values and error intersections |
| Tooling burden | Path-aware errors and generated-call attribution |
| Migration cost | No shipped derived format; baseline establishes one default |
| Deletion alternative | Handwritten codecs repeat the same type structure for each application |

The accepted serializer needs a lossless optional encoding. Configurable alternatives
would add agreements without solving an additional accepted program.

## Revisit if

An admitted type can still produce two distinct values with the same encoding, or a
real protocol cannot be expressed with the default and an ordinary conversion function.
Retain the type and documents as counterexamples before revising the default.

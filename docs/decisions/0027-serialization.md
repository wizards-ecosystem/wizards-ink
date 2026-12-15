# ADR-0027: Serialization Is a Derived Trait

- Status: accepted; ordinal wording amended by
  [ADR-0071](0071-identity-payloads-require-data.md)
- Date: 2026-08-24
- Extends: [ADR-0024](0024-derived-traits.md)
- Extended by: [ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) (the encodings of `Handle`, `Link`, `Arena` and `Graph`)
- Amended on 2026-10-10 by [ADR-0159](0159-json-preserves-optional-states.md): optional layers whose payload codec can emit `null` use a tag; integers remain exact, bytes are octet arrays, and raw floats require finite conversion. Amended on 2026-10-17 by [ADR-0161](0161-json-encodings-are-derived-where-std-json-is-imported.md): a type has an encoding only when its declaring module imports `std.json`. Derived JSON is implemented over an ordinary `std.json`; the bound is spelled `T: json.Json` and the document type is `json.Value`. Amended on 2026-12-12 by [ADR-0238](0238-a-none-struct-field-is-left-out-of-derived-json.md): a struct field that is `None` is left out.

## Problem

`Show`, `Eq`, `Ord` and `Hash` are derived structurally by the compiler
([ADR-0024](0024-derived-traits.md)), and there are deliberately no macros anywhere in
the design ([ADR-0020](0020-simplicity-triple.md)). That combination leaves exactly two
possibilities for "turn this struct into JSON and back": the compiler generates it, or
every user writes a reader and a writer by hand for every type they ever declare.

The second is what Rust was like before serde, and it is the reason this was recorded as
a gap rather than left to the ecosystem: there is no macro system for the ecosystem to
solve it with.

## Decision

**`Json` is a derived trait, structural like the operation traits. A field may name
the key it maps to; nothing else is configurable.**

```wzi
struct User {
    id: Int
    name: String as "user_name"
    tags: List<String>
}

let u: User = try json.parse(text)
let text = json.write(u)
```

- **Derivation is structural and automatic.** A type has `Json` exactly when everything
  it is built from has it — the same rule as `Eq` and `Hash`. `Int`, `Float`, `Bool`,
  `String`, `List<T>`, `Map<String, V>`, `Option<T>`, structs and enums have it;
  functions, `Task`, `Channel` and `resource` do not, and asking is a `missing-bound`
  error naming the part that lacks it.
- **The shape of the type is the shape of the document.** Field name is key name, struct
  is object, `List` is array, `Option` is the value or `null`. An enum is
  `{"variant": payload}` — the one encoding that round-trips without a schema.
- **`as "key"` is the only knob**, and it is not JSON-specific: it declares the field's
  *external* name, for every format that ever needs one. One thing can be said, so it is
  a keyword rather than a configuration language.
- **Reading is a `Result`.** `try json.parse(text)` fails with a path to the offending
  field (`users[3].name: expected String, found Int`), which is ordinary error handling
  ([ADR-0004](0004-try-prefix-errors.md)) rather than a second failure model.
- **Evolution:** unknown fields are ignored on read; a missing field is an error unless
  the field is `Option<T>`, which reads as `None`. That is the whole schema-evolution
  policy, and it is the one that lets a producer add fields without breaking readers.

## Why not the alternatives

- **No configuration beyond the key.** Skip-if-empty, flatten, rename-all-camelCase and
  custom tag names are each individually reasonable and collectively a second language.
  A type that needs one writes `fn to_json(u: User) -> Json` by hand — which is a normal
  function, findable by the same first-parameter resolution as everything else
  ([ADR-0028](0028-stdlib-scope.md) §overriding), and is the honest amount of work for a
  genuinely irregular format.
- **Not opt-in per type.** `Show` is not opt-in, and the reasons are the same: an opt-in
  marker on almost every type is noise, and the structural rule already refuses the
  types that must not be serialized (a `resource` is unique in the world, so writing one
  to a file is meaningless).
- **JSON only, in the box.** It is the format every application hits first. Others —
  msgpack, CBOR, TOML — are ordinary libraries over the same derived trait, because the
  trait describes the *shape*, not the encoding.

## Consequences

- The trait list in [spec/10](../spec/10-traits.md) grows by one when `Json` ships, and
  `<T: Json>` becomes a writable bound. `Data` shipped first and is semantically
  independent.
- `as "key"` is new field syntax in [spec/03](../spec/03-types.md); it is inert for
  every purpose except a format that asks for external names.
- A `resource` has none of the derived traits, which reads as one rule rather than an
  exception list: a resource is not data.
- The derived reader is where a malformed document is refused, so it is a trust boundary
  in the same sense as a foreign binding — but a checkable one, because the compiler
  wrote it.

## Revisit if

The corpus rule bites ([ADR-0016](0016-corpus-split-and-gates.md)): a program that
should work does not, because a real API needs something `as "key"` cannot say and a
hand-written function is unreasonable at that type's size.

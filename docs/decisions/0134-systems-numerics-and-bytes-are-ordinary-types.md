# ADR-0134: Systems numerics and bytes are ordinary types
- Amended by: [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md) (a component receives canonical values and linear handles; "copied resources" is withdrawn)

- Status: accepted
- Amended on 2026-10-10 by [ADR-0155](0155-milestone-evidence-follows-delivery-stages.md) for delivery timing and [ADR-0157](0157-numeric-domains-preserve-their-values.md) for literal domains, precedence and raw NaN behavior. M1 qualifies current execution paths; actual native and component ABI qualification remains G-077/G-078. The fixed-width integers, bit operators, raw floats and `Bytes` are implemented as G-048, G-049 and G-050 ([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md)).
- Amended by: [ADR-0175](0175-five-cuts-give-each-job-one-spelling.md) (no named bit functions; endian, raw-float, wrapping and saturating
  functions live in `std.bytes` and `std.num`)
- Date: 2026-09-04
- Extends: [ADR-0013](0013-numeric-semantics.md) (fixed-width numeric families beside
  `Int` and finite `Float`)
- Extends: [ADR-0058](0058-float-is-total.md) (raw IEEE types do not weaken `Float`)
- Supersedes: [ADR-0073](0073-bitwise-int-uses-the-fixed-width-pattern.md) (operators,
  rather than named functions, become the canonical fixed-width bit surface)
- Extends: [ADR-0089](0089-characters-convert-to-code-points.md) (binary data is `Bytes`,
  never a text or character convention)

## Problem

Owner decision D14 in the
[source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) keeps friendly `Int` and finite
`Float` while adding complete fixed-width numerics, unsigned integers, `Byte`, `Bytes`, bit
operators, explicit overflow modes, and raw IEEE floats. G-048, G-049, and G-050 carry the
implementation and acceptance work.

The current surface is coherent for application arithmetic but incomplete at every foreign
or binary boundary. `Int` is one signed 64-bit type, `Float` deliberately excludes NaN and
infinity, strings distinguish code points from bytes, and ADR-0073 exposes bit operations
only as named `Int` functions. A protocol field, C integer, file buffer, compressed block,
IEEE payload, or Wasm canonical value therefore has no type that states what it is. Using
`List<Int>` as bytes loses contiguity and permits values outside one octet; using `String`
lies about UTF-8; using finite `Float` cannot round-trip foreign NaNs or infinities.

## Program

The generated algorithm corpus already contains the pressure. `counting_bits.wzi` and
`single_number.wzi` need bit operations; `string_to_integer.wzi` tests numeric boundaries;
the package and interop crucibles in [ROADMAP.md](../../ROADMAP.md#m2-authority-package-and-interop-vertical-slice) require SQLite blobs,
zstd buffers, C layouts, and Wasm canonical values. Those programs currently either use the
one `Int` width or cannot be written honestly.

```wzi no-parse
fn decode_header(bytes: Bytes) -> Result<Header, DecodeError> {
    let flags = bytes.read_uint16_be(0)?
    let compressed = flags & Uint16(0x0001) != Uint16(0)
    Ok(Header(flags: flags, compressed: compressed))
}
```

## Decision

**Fixed-width numerics, bytes, and raw IEEE values are ordinary value types governed by the
same conversion, ownership, trait, tooling, and backend rules as every other type.**

The signed types are `Int8`, `Int16`, `Int32`, `Int64`, and `Int128`; the unsigned types are
`Uint8`, `Uint16`, `Uint32`, `Uint64`, and `Uint128`. `Int` is the friendly spelling for
`Int64`, and `Byte` is the friendly spelling for `Uint8`; aliases do not create distinct
runtime representations or overload identities. Ordinary arithmetic traps on overflow in
every build mode. Conversions between widths, signs, integers, and floats are explicit and
checked. Each arithmetic operation has explicit checked, wrapping, and saturating families;
no build flag changes its meaning. Shifts reject negative or out-of-range counts. `&`, `|`,
`^`, prefix `~`, `<<`, and `>>` are the canonical bit surface for fixed-width integers, and
the M1 parser record resolves their existing pattern, closure, reference, and generic-token
contexts without adding alternate spellings. ADR-0073's named operations may remain as
ordinary library functions, but they are not a second canonical language surface.

`Bytes` is contiguous binary storage with value semantics. It supports O(1) slices backed
by copy-on-write storage, indexing to `Byte`, bulk file and network I/O, endian-aware numeric
reads and writes, and explicit checked UTF-8 conversion in both directions. A `Bytes` value
is not text and carries no hidden encoding. A retained small slice may keep its backing
allocation exactly as a string slice may today, and tooling reports that cost; mutation
separates shared storage before writing. A native view borrows one contiguous region only
for the generated call boundary and cannot escape it.

`Float` remains the finite binary64 domain of ADR-0058. `Float32` and `Float64` are raw IEEE
types for data formats, hardware, scientific work, and foreign ABIs. They preserve NaNs,
infinities, signed zero, and promised payload bits; they do not acquire `Ord` or ordinary
hash semantics by pretending IEEE comparison is total. Explicit total-order and bitwise
identity helpers serve formats that require them. Converting a raw value to `Float` is
checked and refuses every non-finite result.

All of these types participate in generics, formatting, serialization, derived traits,
constant evaluation, the tree walker, VM, native backend, portable artifacts where their
artifact version admits them, Wasm canonical ABI, and generated native ABI contracts. A
backend that cannot preserve the selected width or raw bits refuses the program or artifact;
it never widens silently.

## Rejected

- **Use `Int` for every integer boundary.** It cannot state an ABI width or unsigned range,
  and checked narrowing at every call site recreates the missing type system in conventions.
- **Use `List<Int>` or `String` for bytes.** The first is non-contiguous and admits invalid
  octets; the second confuses arbitrary data with UTF-8. Both make a native view depend on a
  conversion the program did not request.
- **Let release mode wrap.** One source program would have two arithmetic meanings, directly
  contradicting ADR-0013. Wrapping and saturation are operations, not compiler modes.
- **Put NaN and infinity into `Float`.** That breaks the existing total equality and order
  contract. Raw IEEE values are a separate need and therefore a separate type family.
- **Keep named bit functions as the only surface.** Binary protocol and algorithm code is the
  accepted case where conventional operators communicate the operation more directly, and
  D14 explicitly spends the syntax budget on them.

## Interactions

- Memory: `Bytes` uses the existing COW window and last-use machinery. Contiguous storage and
  call-bounded native views add no borrowed lifetime syntax.
- Effects: numeric and in-memory byte operations are authority-free. Bulk I/O carries the
  effect of the host operation, not an effect invented by `Bytes`.
- Authority: a byte buffer grants no authority. Reading or writing a file, socket, component,
  or native resource still requires the capability of that boundary.
- Concurrency: numeric values and `Bytes` are `Data` and cross tasks by value under
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md); unique backing storage may
  move and shared storage separates without changing observations.
- Tooling: literals, conversions, overflow modes, widths, endian operations, retained backing,
  and raw-float status appear in diagnostics, hover, formatting, and memory explanations.
- Native and component boundaries: generated contracts name exact numeric layouts and bound
  every byte view to the call. Components receive canonical values or copied resources, not
  an unchecked host pointer.
- Self-hosting: lexer, artifact, package, and binding work needs `Bytes`; the M1 delivery is
  part of the Foundation Baseline the M4 compiler is written against.

## Migration status

M1, before the Foundation Baseline under
[ADR-0126](0126-stability-is-earned-in-stages.md). Existing `Int` and `Float` programs keep
their meaning. The new type names and bitwise forms are currently refused, so admitting them
does not reinterpret a compiled program and needs no migration epoch under
[ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md). The M1 implementing record
owns any lexical collision found by the required grammar validation.

## Acceptance

Research gate: G-048, G-049, and G-050 at M1. The corpus covers every boundary value and
conversion on constant evaluation, tree walker, VM, native, Wasm, and portable artifacts;
endianness, formatting, hashing, generics, and C ABI layout; file and network buffers, zstd,
SQLite blobs, the Wasm canonical ABI, large slices, retained backing, and task sends; and
raw IEEE conversion, total-order helpers, serialization, payload preservation where
promised, and backend bit equality. No systems API in the accepted surface uses `List<Int>`
as bytes.

## Rationale

The application types stay friendly because most programs need a signed counter and a
finite number, not a numeric taxonomy. Boundary code needs the opposite: exact widths,
explicit conversions, byte order, raw bits, and a contiguous buffer. Making those ordinary
types keeps the distinction local to the value that needs it and lets the existing generic,
ownership, effect, and tooling mechanisms do the rest.

The split between finite and raw floats follows the same rule as text and bytes. One type
optimizes for lawful ordinary programming; the other faithfully represents foreign data.
Collapsing either pair makes the common case inherit every edge case, while keeping them
separate makes conversion the visible trust boundary.

## Revisit if

- The M1 grammar corpus finds an unavoidable ambiguity between the six accepted bit
  operators and existing closures, references, patterns, or generic syntax. The superseding
  record must retain the operations and choose one unambiguous canonical spelling.
- A supported ABI requires a numeric width or floating representation these families cannot
  express without lossy conversion. Add the type by record rather than weakening an existing
  type's representation.
- O(1) `Bytes` slicing creates unacceptable retained-backing behavior in a representative
  service even with tooling visibility. Revisit the slice representation, not the text/binary
  distinction.

**Amended 2026-11-09.** The interactions bullet for native and component boundaries (lines 114-116) says components receive "canonical values or copied resources". A resource is linear and has no copy. Resolving C14, a component receives canonical values by copy, and a resource as a linear `own` handle that is closed exactly once, with a call-bounded `borrow` read as a `read` parameter ([ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)). The native half of the bullet stands: byte views are bounded to the call ([ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md)).

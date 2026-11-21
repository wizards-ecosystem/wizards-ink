# ADR-0128: There are two foreign boundaries
- Amended by: [ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) (the `borrow` of the sketch reads `read`; the contract's clauses and call mechanism), [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md) (the component runtime) and [ADR-0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md) (the four classes form a set joined through calls),
  [ADR-0203](0203-eight-corrections-close-the-m2-audit.md), [ADR-0208](0208-two-corrections-close-the-claims-audit.md) (the empty class is spelled `checked`)

- Status: accepted
- Date: 2026-09-04
- Supersedes: [ADR-0026](0026-interop-components.md) decision sentence "There is no
  linking boundary in Wizzy." and its component-only rule; the
  [decisions index](README.md#rejected-by-a-decision) rejection "Linked foreign code"
- Amends: [design/authority.md](../design/authority.md) (the escape-hatch bullet),
  [os-userland.md](../os-userland.md) (the two "no FFI" sentences)
- Extends: [ADR-0009](0009-layered-authority.md), [ADR-0084](0084-information-flow-is-not-authority.md)
- Reaffirms: [ADR-0056](0056-reserved-ledger.md)'s shut row for `unsafe` and `extern`

## Problem

Owner decision D05 in the [godfile](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) reads: "Two foreign
boundaries: capability-enforced Wasm components and trusted generated native C-ABI
bindings." Constitution item 11 states the same commitment as identity: "Wasm components
provide portable, isolated, capability-enforced composition. A native C-ABI boundary
provides trusted high-performance/platform integration through generated checked
bindings. The language never pretends trusted native code was proved safe."

The law it collides with is [ADR-0026](0026-interop-components.md), whose decision
(lines 34-35) is: "Foreign code is a WebAssembly component, instantiated with exactly the
imports it is handed. There is no linking boundary in Wizzy." Its consequences (lines
89-90) removed the class that would have described native code: "`caps.unsafe` and the
⊤-authority manifest category are **removed** from design/authority.md. They existed to
describe the hole." Three documents still carry the older or the removed position at
once:

- [design/authority.md](../design/authority.md) lines 143-145 keep the bullet ADR-0026
  said it removed: "anything reaching `unsafe.ffi`, `proc.spawn`, or dynamic code loading
  reports as **⊤ full-authority-equivalent**, never as a peer of `fs.read`". The
  `FULL_AUTHORITY` list in [authority.rs](../../crates/wizc/src/authority.rs) implements
  it.
- [os-userland.md](../os-userland.md) section 3.2 (lines 104-114) rules that "the ABI is
  reached through builtins and capability values, never through FFI", and its section 14
  (line 402) restates it: "No FFI is required, and none should be added for this."
- The [decisions index](README.md#rejected-by-a-decision) lists "Linked foreign code" as
  rejected by ADR-0026, reopenable only by a measurement of component overhead.

ADR-0026's argument was exact: a linked call is a hole, because foreign code enters the
address space and is trusted with everything in it, and the derived manifest, simulation
adequacy, and flow labels all stop there. The argument is still right about what a
linked call *is*. It was wrong about what follows. Refusing every native call does not
close the hole; it moves the whole native world, SQLite, zstd, every platform library, to
the far side of a boundary that requires each of them to be recompiled to Wasm before a
Wizzy program can use it. That is an island, and the second crucible in G-110 (a
package/interop application with real dependencies) cannot be written on it.

ADR-0026's own revisit trigger was a measurement: "Component-model overhead proves fatal
for a use case that genuinely matters and cannot be restructured". That measurement was
never taken, because no component boundary exists to measure. The trigger did not fire.
The owner decided under D05 with the package/interop crucible as the accepted program,
and this record says so rather than pretending the old trigger was met.

[os-userland.md](../os-userland.md) section 6.1 (lines 197-203) also records a fork this
record must name: ADR-0026 says a Wizzy program *is* a component, while the OS's D-72
makes core Wasm and `wasip1` first-class and holds the Component Model as a watch item.

## Program

[examples/v0.3/http_service.wzi](../../examples/v0.3/http_service.wzi) is a service
over the standard library's outer ring ([ADR-0028](0028-stdlib-scope.md)). The sketch
stops at `std.http` and `std.json` because that is where the standard library stops. A
service that stores anything needs SQLite; one that ships anything compressed needs zstd;
one that runs on the Wizard's OS needs the platform's handle ABI, which
[OS-userland study](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/os-userland-study-2026-09-04.md#1-why-this-is-a-candidate-at-all) section 1 describes.
Under ADR-0026 each of those is reachable only after being compiled to a component, and
none of them ships that way.

The shape of the native contract, with the spelling reserved:

```wzi no-parse
// A native binding is a contract the compiler checks a generated wrapper against.
// Every field below is required; none is inferred from a C header.
binding zstd from "libzstd" {
    abi: c
    trust: trusted-native
    fn compress(src: borrow Bytes, level: Int32) -> Result<Bytes, ZstdError>
        // ownership: caller keeps src; result is owned by the caller
        // bounds: src pointer and length are one argument, checked before the call
        // blocking: yes, bounded by input size; suspension: none
        // thread affinity: any; callbacks: none; reentrancy: none
        // errors: negative return is an error code; cleanup: none
}
```

## Decision

**Wizzy has exactly two foreign boundaries, and each one says what it proves. A Wasm
component is the isolated, capability-enforced boundary: it receives exactly the imports
it is handed, values and resources cross by the canonical ABI, and replacement
capabilities put it inside the simulation. A native C-ABI binding is the trusted
boundary: a declarative contract names the ABI and calling convention, layout and
alignment, ownership, transfer, borrow duration, pointer-length bounds, nullability,
callback escape and reentrancy, blocking and suspension, thread affinity, errors,
cleanup, and the capability and trust class, and the compiler generates the only wrapper
that touches the foreign code. Ordinary application source never manipulates raw
pointers.** Every foreign reach is classified as one of four evidence classes, and every
surface that reports authority reports the class beside it: `proved` (the compiler saw
every line; the manifest is derived from inferred effects under
[ADR-0080](0080-uses-projects-nominal-captures.md) and
[ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md)),
`component-enforced` (authority is what the instantiation handed over, enforced by the
boundary; flow labels are conservative at the boundary under
[ADR-0084](0084-information-flow-is-not-authority.md); a trap is contained),
`trusted-native` (the wrapper is checked against the contract; the code beneath it is
trusted with the contract's declared authority and nothing in the language claims it was
proved; simulation, memory isolation, and crash containment stop at the call), and
`opaque-native` (native code with no contract: full-authority-equivalent, the top of the
lattice, reported the way `proc.spawn` is reported and silenced only by an audit entry).
The surfaces are compiler queries, `wzi capabilities`, package manifests, the lockfile,
documentation, audit mode, diagnostics, and generated API docs; a wrapper never erases
the class of the code underneath it. Raw linking stays refused: `extern` and `unsafe`
remain shut under [ADR-0056](0056-reserved-ledger.md), a binding is declared and
generated, never written by hand against a symbol table, and the standard library's
minting core stays the runtime's trusted computing base as ADR-0026 already said.

The fork [os-userland.md](../os-userland.md) section 6.1 records is decided as follows.
The component boundary is the Component Model with the canonical ABI, because that is
the only Wasm surface whose imports are typed well enough for `component-enforced` to
mean anything. Delivering a Wizzy program to a host as a core `wasip1` module is a
backend output format, not a foreign boundary; it belongs to the platform seam G-082
names, is decided in the record that lands that seam, and this record does not require
the OS to adopt the Component Model.

## Rejected

- **Component-only interop, ADR-0026's rule kept.** The island: SQLite, zstd, and every
  platform library reach Wizzy only after a rewrite or a recompilation to Wasm that
  their maintainers have not done, so the package/interop crucible cannot be written and
  the OS userland cannot reach its own ABI. A boundary nobody can cross protects nothing.
- **Unrestricted native pointer programming, an `unsafe` block and a hand-written
  `extern` declaration.** It puts the hole in application source, where every reader
  must audit every block, and it makes the trust class a property of a paragraph rather
  than of a declared module. `unsafe` and `extern` stay shut under
  [ADR-0056](0056-reserved-ledger.md); the godfile refuses "ordinary unrestricted
  native pointer programming" outright.
- **One boundary that pretends to be both, a native call reported as `proved`.** This is
  the exact hole [design/authority.md](../design/authority.md) cites from the NDSS Deno
  study: a full-authority reach listed as a peer of `fs.read`. Constitution item 11
  forbids it in one sentence.

## Interactions

- **Memory.** A component crosses `String`, `List<T>`, `Option<T>`, `Result<T, E>`, and
  `Bytes` ([ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md)) by the
  canonical ABI and a foreign handle as a linear resource
  ([ADR-0025](0025-resource-cleanup.md)). A native contract's ownership, transfer, borrow
  duration, and bounds fields are the only place a boundary-specific ownership fact
  appears in source, which is what constitution item 5 permits. No raw pointer is a
  Wizzy value on either side.
- **Effects.** A component's imports and a binding's declared effects enter the caller's
  `uses` clause by ordinary inference, exactly as ADR-0026 said of components. The
  blocking and suspension field decides whether a call is a scheduler-visible blocking
  operation; the public `uses` ceiling of ADR-0080 is unchanged.
- **Authority.** A component narrows a capability at instantiation and is the first user
  of attenuation, which G-070 delivers under
  [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md). A native
  binding's trust class is recorded in the package manifest and the lockfile and shown
  in the install diff; `opaque-native` is full-authority-equivalent and the audit mode
  of ADR-0129 reports it as such.
- **Concurrency.** The thread affinity, callback escape, and reentrancy fields are the
  contract's answer to a foreign call re-entering the scheduler; a component trap is a
  fault domain under
  [ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md), and a
  native fault is not contained, which is what `trusted-native` says.
- **Tooling.** Every surface named in the decision carries the class. `wzi capabilities`
  gains the four values; a diagnostic that refuses `extern` names this record; generated
  API docs print the class beside every foreign function.
- **Native and component boundaries.** This record.
- **Self-hosting.** [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)
  lets a small foreign substrate remain beneath the self-hosted compiler; that substrate
  is reached through `trusted-native` bindings and is reported as such. The embedded Wasm
  runtime ADR-0026 accepted stays accepted.

## Migration status

Pre-baseline, landing at M2 under
[ADR-0126](0126-stability-is-earned-in-stages.md). Nothing compiles with either boundary
today: the `component` word is claimed and `extern` is shut under ADR-0056, and both
forms are reserved landing sites under
[ADR-0122](0122-the-freeze-covers-what-compiles.md), which commits the shape and not the
spelling. No migration epoch is needed ([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).
A pinned project experiences nothing until it declares a component or a binding.
The `extern` message at [parser.rs](../../crates/wizc/src/syntax/parser.rs) line 307 and
the `no-unsafe` explanation in [explain.rs](../../crates/wizc/src/explain.rs) are updated
in this slice to name this record beside ADR-0026.

## Acceptance

Research gate: the package/interop crucible in [ROADMAP.md](../../ROADMAP.md#m2-authority-package-and-interop-vertical-slice) rows
G-077 and G-078 at M2. It passes when an SQLite/zstd-class binding, a callback-heavy API,
and bidirectional C calling a Wizzy export run through generated wrappers with their
class reported on every surface named above, and one untrusted component is denied
filesystem and network authority it was not handed.

## Rationale

Every language that reaches the native world does it one of two ways, and the record is
consistent. Rust's `unsafe extern`, Zig's `@cImport`, and Go's cgo put the hole in
application source and ask the reader to find it; Java's Panama and Swift's C interop
generate a checked wrapper from a declared description and keep application code free
of addresses. Erlang's NIFs are the cautionary case: a hand-written native function
crashes the whole node, and the platform's documentation says so instead of hiding it.
The contract-and-generated-wrapper route is the one that scales to a reader who did not
write the binding, and it is the one whose trust class can be a field rather than a
convention.

The four classes are what makes two boundaries honest rather than one boundary in two
costumes. `component-enforced` is stronger than `trusted-native` on isolation,
simulation, and containment and weaker on cost and reach; a reader who sees the class
knows which guarantee stops where, which is G-079's acceptance in one sentence. Restoring
the full-authority-equivalent class for `opaque-native` code undoes the one change in
ADR-0026 that removed information: a category that describes a hole is exactly what a
manifest needs when the hole exists, and [authority.rs](../../crates/wizc/src/authority.rs)
never stopped implementing it.

The cost is the one ADR-0026 named and refused to pay: a native call is a place where
the language's own proof stops. The answer is to say so on every surface, not to forbid
the call. A capability proof that ends at a labelled boundary is worth more than one that
ends at an island's shore.

## Revisit if

- A proved boundary can be extended through native code: a checked contract, a verified
  wrapper, or a hardware isolation mechanism lets a native call keep the manifest
  `proved`. The `trusted-native` class then shrinks, and the record that shrinks it names
  the mechanism and its evidence class.
- A component-model runtime meets the native tier's cost on the SQLite and zstd
  crucibles. The native boundary then stays for platform integration only, and the record
  that narrows it carries the measurement ADR-0026 asked for.

**Amended 2026-11-09.** The section references to [os-userland.md](../os-userland.md) above (sections 3.2, 6.1 and 14, and the two "no FFI" sentences) point into the historical OS-userland study, now on the evidence tag; the page itself has only the sections "Scalar compiler handoff", "Foundation work for the OS" and "Cross-repository evidence", and its foreign-boundaries row already cites this record. The sketch's `borrow Bytes` reads `read Bytes` ([ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md)). The four evidence classes are held as a set on every callable summary and joined by union through calls, so a wrapper cannot erase one ([ADR-0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md)). The fork over a core Wasm module is decided in text and deferred in delivery by [ADR-0199](0199-two-drivers-two-budgets-one-deferred-output.md).

**Amended 2026-11-15.** The class this record calls `proved` is spelled `checked` on every surface ([ADR-0208](0208-two-corrections-close-the-claims-audit.md)): it says the compiler checked every line a callable reaches, and the language claims no proof of it.

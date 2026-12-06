# ADR-0114: Portable Bytecode Is a Closed Runtime Contract

- Status: accepted
- Amended by: [ADR-0180](0180-two-engines-with-separate-jobs.md) (`wzi build` will produce a native executable, and that row's record names how the image is requested; nothing changes before then), [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) (its item 1 names how this image is requested once `wzi build` writes executables; the record that delivers G-138 retires it with `wizrun`)
- Date: 2026-08-30
- Extends: [ADR-0011](0011-interpreter-before-vm.md),
  [ADR-0083](0083-one-runtime-driver.md), and
  [ADR-0100](0100-only-bound-clean-programs-execute.md)
- Moves forward: the serialized-artifact and reproducible-output parts of the v0.3/v0.4
  roadmap, without opening self-hosting or the package gate

## Problem

The VM currently runs only an in-memory `Program`. That value retains compiler IDs,
checked-program identity, source spans and tables owned by `wizc`; its executor in turn
borrows the `Checked` program. There is no command that produces a program artifact and
no runtime that a bare target can link without the compiler and `std`.

Serializing Rust's current object graph would preserve every unwanted dependency and make
implementation layout the file format. Embedding source and re-running the compiler would
not be an artifact at all. A host-only runner inside `wzi` would likewise hide the compiler
behind a command rather than establish a target runtime boundary.

## Decision

**`wzi build` emits a canonical, versioned bytecode image, and `wizrun` executes that image
through a compiler-independent `no_std + alloc` runtime.**

- `wizrt` owns the artifact format, validation, portable instruction types and execution
  engine. It is `#![no_std]`, uses only `core` and `alloc`, and has no feature that links
  `wizc`, syntax, checking, source locations, filesystem APIs or host I/O.
- `wizc` is the sole producer. It lowers the already checked and exact-module-bound VM
  program into `wizrt` instructions. The exporter is closed: an operation outside the
  current portable set returns a typed `UnsupportedInstruction` error and emits no bytes.
  It never stores source as an escape hatch and never substitutes another compiler.
- The first format is the scalar bytecode core needed to prove the boundary: integers,
  booleans, strings, unit, register moves, checked integer arithmetic, comparison,
  branches, direct function calls, return, and the explicitly identified console and
  panic operations. Aggregate, closure, concurrency and other builtins remain refused
  until their runtime representations move behind the same boundary.
- `wzi build [file] --output <path>` fails unless checking is clean, a `main` entry exists,
  every reachable instruction is portable, and the destination can be installed without
  overwriting through an alias. It writes bytes only after the complete image validates.
- `wizrun <artifact>` is a host adapter that depends on `wizrt`, not `wizc`. The runtime
  sees a narrow `Platform` trait; the host adapter supplies console operations, and a
  minimal allocation-only adapter exercises the identical artifact in tests. Target
  authority is supplied by a later platform adapter, never inferred from artifact effect
  metadata.
- The file begins with an exact magic and major/minor format version and contains explicit
  section lengths and counts. Integers are little-endian. Strings are UTF-8. Fields and
  sections have one order. Decoding uses checked arithmetic, exact consumption, bounded
  counts and indices, and rejects unknown versions, opcodes, trailing bytes and malformed
  control flow before execution.
- Encoding is canonical. It contains no paths, timestamps, process IDs, hash-map order,
  pointer identities or compiler allocation order. The same locked compiler and source
  must produce byte-identical output in two clean directories; CI retains the commands
  and digests that establish this rather than accepting an in-process double call alone.
- Each portable instruction lands with a compiler/portable-runtime differential fixture.
  Removing or changing its encoder, decoder, validator or executor must make a named test
  fail. Expanding the portable set is migration of the existing VM boundary, not a second
  language implementation.

The initial ABI tokens are `wizzy.bytecode-v1`, `wizzy.runtime-v1`, and
`wizzy.effects-v1`. The Wizard's OS handoff may pin those exact strings, but this decision
does not choose that operating system's platform ABI or grant any authority.

## Rationale

A closed subset gives the boundary an executable first proof without pretending the
current compiler-coupled VM has already been extracted. Explicit refusal is forward
compatible: later operations acquire one representation and one differential contract,
while old runtimes reject a newer major version or unknown opcode.

Putting decoding and validation in `wizrt` means every host and target adapter accepts the
same bytes under the same bounds. Keeping filesystem and console work in adapters preserves
ADR-0083's one operation boundary while allowing a target whose I/O is capability-based
and asynchronous.

## Rejected

- **Serialize `Program` with serde.** Its compiler identities, spans and maps are exactly
  what the artifact boundary removes, and Rust layout is not a compatibility contract.
- **Store source in the artifact.** That merely delays compilation and cannot run without
  the compiler.
- **Make `wzi` run the artifact.** The process would still link the compiler, so dependency
  separation would be unproved.
- **Wait until every VM operation is extracted.** That leaves serialization, validation,
  platform separation and reproducibility untested until one large migration.
- **Silently fall back to the in-memory VM.** A build command that sometimes emits a
  different execution mechanism is not a closed artifact contract.
- **Use JSON or a Rust-derived encoding.** Both admit representation choices the runtime
  does not need and make canonical validation harder than the small binary contract.

## Revisit if

The portable set needs an incompatible representation, a target requires streaming decode
without retaining the image, or measured runtime density rejects the bytecode route. A
major format change remains explicit; it does not reinterpret version 1 bytes.

**Amended 2026-12-05 by [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md).** The Decision's "`wzi build` emits a canonical, versioned bytecode image" reads: `wzi build` emits it when asked as ADR-0230 item 1 says, and otherwise writes an executable. `--output` keeps every rule this record gives it. The contract is otherwise unchanged until G-138 delivers the core Wasm module of ADR-0199; the record that delivers it retires this image and `wizrun` together.

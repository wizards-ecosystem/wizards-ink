# ADR-0214: WIR-M has one image, and the substrate reads it through the verifier

- Status: accepted
- Date: 2026-11-16
- Extends: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (the seam between
  the closure and the substrate it lets stay Rust), [ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md)
  (what the portable image is not)
- Amended by: [ADR-0222](0222-a-bound-requirement-call-indexes-its-conformance.md) (format version 2,
  2026-11-22: bound calls, their tables and a session main's persistent locals; version 2 also
  carries a field load's block flag and the loop back-edge instruction of
  [concurrency.md](../design/concurrency.md#preemption-fuel-not-signals)),
  [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)
  (typed register verification is required before the Wizzy compiler is the compiler of record),
  [ADR-0229](0229-generated-wrappers-are-trees-with-names-no-program-can-write.md) (format version 4,
  one past the version it replaced: a module's location is its path and source, with no table
  mapping generated text to a declaration),
  [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) (the second Revisit-if is answered; an image never authorizes its own launch)
  [ADR-0237](0237-a-launch-is-derived-from-the-verified-image-it-runs.md) (a launch is derived from the image's code, not its entry effects)
- Amended 2026-11-30 (format version 3): each cleanup owner records whether its type can hold a
  resource, and the ownership class `resource` tells such a linear value from one whose type cannot
  hold one, so the verifier refuses an owner released unsearched that may hold one
- Amended 2026-12-06 (format version 5): a builtin is named by the signature its row of the language
  table writes, which the decoder reads without the checker
- Amended 2026-12-06 (format version 6): the image names the prelude's `Arena` and `Graph` struct
  types after the fault kind, which the verifier checks are in the type table, so the runtime shows
  a domain and counts its retirement ([ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md))
- Amended 2026-12-07 (format version 7): the image holds only the bodies `main`, the tests and the
  resource closes reach, and its function and constant tables are those bodies' alone ([ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) item 3)
- Amended 2026-12-07 (format version 8): a function and a closure body name which instance of their site
  they are, so a generic function's instances in a monomorphized image share its site ([ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) item 3)
- Amended 2026-12-07 (format version 9): register types replace the scalar annotations; a body
  carries its entry types, its result's representation, narrowings and frames, and a capture its
  representation ([ADR-0228](0228-every-register-has-a-type-at-every-instruction.md))
- Amended 2026-12-12 (format version 10): direct builtin call results come from the catalogue.
  A direct builtin call carries a narrowing only when the catalogue leaves the representation erased.
  The verifier refuses version 9, whose writers could emit narrowings for known builtin results.
- Amended 2026-12-12 (format version 11). A component export takes an owned resource as the
  whole wrapper until every argument and the instance have been checked. Version 10 passed a
  bare handle without its cleanup obligation. Both writers now preserve the wrapper so a
  refused call retires it through the same shielded cleanup as any other failed call. Only a
  borrowed parameter crosses as a handle. The reader enforces the resource positions in spec 15.
- Amended 2026-12-12 (format version 12): the image carries a type table and every register type
  names an entry of it ([ADR-0236](0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md)
  item 2).

## Problem

A compiler written in Wizzy has to hand what it compiles to the Rust substrate that ADR-0127 lets
stay Rust: the WIR-M verifier, the VM, and later the Cranelift lowering. WIR-M had no serialized
form. `Program` in `crates/wizc/src/vm/code.rs` was an in-memory value whose closure table was a
`HashMap`, whose identifiers were the checker's, and which the VM could not run alone: the machine
read the checker's world for every name it printed, every resource it closed and every prelude type
it built, and read the loaded modules for every location a panic showed.

The only serialized program in the tree is the portable image of ADR-0114. It carries `Int`, `Bool`,
`String` and unit in 32 opcodes and no aggregate, closure, generic body or `Bytes`
([portable-bytecode.md](../design/portable-bytecode.md#version-1-source-boundary)), and it is read by
`wizrt`, a `no_std` runtime with no dependencies that an OS owner can pin. So the question is whether
the compiler's output is that image grown to the whole language or a separate seam, and, either way,
what makes its bytes trustworthy enough to run and stable enough for the fixed point B = C to compare.

## Program

Every program the corpus runner (`crates/wizc/tests/corpus.rs`) executes, from
`examples/v0.1/hello.wzi` to the [rehearsal compiler](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost), reaches the VM through
its image, because compiling a program is lowering it, encoding it and decoding it through the
verifier; there is no other handoff from the compiler to the VM. Every recorded stdout, stderr (panic
text and stack included), exit code and cleanup order is therefore an image run's. A sample of the run
programs must compile to the same image twice, the rehearsal compiler's second time from a copy of its
project in another directory, and the nightly soak requires the same of every run program.

## Decision

**WIR-M has one serialized form, the WIR-M image: `vm::image::encode` writes it in stage 0,
`vm::image::decode` reads it in the substrate and returns a program only after the existing WIR-M
verifier accepts it, and `vm::compile` hands the VM nothing else, so every run is an image run. The VM
reads nothing from the checker. It is a separate seam from the portable image.** The format is specified in
[compiler-architecture.md](../design/compiler-architecture.md#the-wir-m-image), precisely enough for an
encoder written in Wizzy. Everything a run reads is part of the program: the names, shapes, resource
closes and prelude types of the checked world as `RunWorld`, the entry and the effects it needs (what an
unflagged launch grants), and each module's shown path and source as `Locations`. A module is shown by
a path relative to its project, or by its package-qualified name when it lies outside the project, so
two checkouts of one source give the same bytes. The image is canonical: bodies keep
the compiler's order, the closure table is written in key order, builtins are named by signature
rather than by the checker's index, every other identifier is a position in a table the image itself
carries, and the image holds no absolute path, time, host name or producer identity. The decoder
accepts only bytes the encoder could have written, so an accepted image re-encodes to itself. The
image names its format version and a language level, empty for the first level, and the decoder
refuses either when it does not know it. It checks every count against the bytes that remain before
allocating, bounds every recursion and every quantity the verifier's work grows with, and checks what
the verifier takes on trust from the compiler: names that resolve and spans that render. An image is as trusted as the compiler that produced it, and `wzi` never runs
an image from a source it would not run a native executable from. `wzi build` keeps emitting the
portable image, and no command reads a WIR-M image from a file yet.

## Rejected

- **The portable image grown to the whole language.** The two have different readers with different
  budgets ([ADR-0199](0199-two-drivers-two-budgets-one-deferred-output.md)). `wizrt` would have to
  carry the heap, the scheduler, cleanup plans and every builtin to read a whole-language image, which
  is the shipped-runtime budget swallowing the host-tooling one. And the portable image's job is a
  frozen contract that changes only by a versioned migration with a differential and a refusal test,
  while the WIR-M image changes whenever WIR-M gains an instruction. The two are not one format in two
  spellings: the portable image is translated from a scalar subset of WIR-M into its own typed
  instruction set with its own dataflow type verifier, and its future on a target is the core Wasm
  module of ADR-0199, not growth.
- **A serialization crate's format (serde with bincode, postcard or CBOR).** The bytes would be
  whatever a derive makes of Rust's structs, so renaming a field or reordering a variant would change
  the format silently, and an encoder in Wizzy would have to reproduce a Rust data model. Those formats
  also accept more than one encoding of a value in places (CBOR's lengths, map order), and the fixed
  point needs exactly one.
- **A textual WIR.** It is larger and slower to read, and its whitespace, number spellings and escapes
  are more canonicalization rules, each a place where two compilers can disagree. A text dump of the
  image is a tool to add when someone needs to read one.
- **Wasm as the interchange.** WIR-M's ownership classes, cleanup plans, failure probes and writebacks
  are what the verifier checks and the VM runs, and Wasm has none of them, so they would travel in
  custom sections that are this format again inside another. Lowering to Wasm is a backend, which
  ADR-0199 already decided for the target.
- **Renumbering the program to what `main` reaches.** The image would be smaller, but every function,
  constant and builtin reference would be rewritten, and the program a reader sees in the image would
  stop being the program the compiler built. Every identifier already indexes a table the image
  carries, which is what self-contained needs.
- **Wiring `wzi run image.wzm` and `wzi build --image` now.** ADR-0180 item 8 leaves naming how the
  image is requested to G-109's record. The image already carries what an unflagged launch grants; a
  launch narrowed by `--allow` still reads the checked program's effect hierarchy and native reaches,
  which that record adds with the flag.
- **Keeping an in-memory handoff beside the image.** Two routes from the compiler to the VM would let
  the image drift from what runs, and the corpus would have to run every program twice to notice.

## Interactions

- **Memory:** none. The image carries the ownership pass's results exactly, and the verifier checks
  them again. The decoder's allocation is proportional to its input.
- **Effects:** none. Effects are checked before a program is compiled, and an image is made only from a
  program that checked clean.
- **Authority:** the image grants nothing. A launch is authorized before the engine starts. The image
  carries the effects the entry needs, so `Launch::unflagged_for` makes an unflagged launch from the
  program alone, which the corpus runner uses.
- **Concurrency:** none. Tasks, scopes, supervision and channels are instructions like any other.
- **Tooling:** every compilation goes through the image, the corpus runner samples determinism and
  the soak sweeps it, and the fuzz matrix gains the `wirm_image` target, seeded from corpus images. A
  panic in a project now shows the module's path relative to the project, not an absolute one.
- **Native and component boundaries:** the native tier lowers the decoded program, like the VM runs it;
  both run only images the toolchain's compiler just wrote. Component and binding declarations travel in
  the image, and a launch opens libraries from them.
- **Self-hosting:** this is the seam of ADR-0127. A Wizzy compiler (stage C4) emits images, the Rust
  verifier is the independent check on each, and B = C compares images byte for byte. Module paths
  are relative to the project, so images built in two checkouts agree.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program changes meaning. A
panic location in a project prints a project-relative path where it printed an absolute one. The image
is version 1 and only the toolchain that wrote it reads it.

## Acceptance

`cargo test -p wizc --test corpus`: every run program and project runs through its image with its
recorded output, and a sample compiles to one image twice, a project's second time from another
checkout; `every_program_compiles_to_one_image`, ignored and run by the nightly soak, holds that for
every run program. The `wirm_image` fuzz target, in the nightly matrix: decoding never panics, and
every accepted image re-encodes to its own bytes.

## Rationale

The prior art that holds up is the one that verifies what it loads. Wasm's binary format is a fixed
sequence of sections with one encoding per value, and a module is validated before it can run; the
JVM checks a class file's structure and then verifies its bytecode before linking it. CPython's
`marshal` is the warning: its documentation says it is "not intended to be secure against erroneous
or maliciously constructed data", because nothing checks what it loads. This image follows the first
two as far as the existing verifier goes. That verifier proves structure, initialization, places and
ownership but not the kind of value a register holds, so an image is trusted as far as types go, and
the record says so rather than calling the seam a sandbox. rustc's crate metadata and Zig's ZIR show
the other half: an internal format versioned with the toolchain can change freely, provided nothing
outside the toolchain pins it, which is why this image is not the portable one. Erlang's BEAM files
keep a chunked layout so that new chunks can be added; here a fixed order and an exact version are
simpler, and the version changes when the layout does.

Source read for this record: the [`marshal` module documentation](https://docs.python.org/3/library/marshal.html).
The WebAssembly [binary format](https://webassembly.github.io/spec/core/binary/index.html) and
[validation](https://webassembly.github.io/spec/core/valid/index.html), the JVM's
[class file verification](https://docs.oracle.com/javase/specs/jvms/se21/html/jvms-4.html#jvms-4.10),
rustc's metadata, ZIR and the BEAM chunk layout are described from prior knowledge and were not
re-read.

## Revisit if

- Any use of an image from a source the toolchain does not trust as it trusts its own compiler, a
  registry distributing images or a runtime loading one from a stranger: typed register verification,
  proving the kind of value each register holds as the JVM's verifier does, is required before that
  use.
- The separable runtime of G-109 runs an image without the compiler: the portable image's scalar role
  on the host then has no reason to stay separate, and G-109's record decides what `wzi build` emits.
- B = C shows a difference the format causes rather than the compiler, such as an order the encoder
  does not fix.

**Amended 2026-11-22 by [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md).** The first Revisit-if gains a second trigger that has fired: before the Wizzy compiler becomes the compiler of record (G-113), the WIR-M verifier checks everything the VM and the native lowering rely on about an image, register types included, because that compiler's images then have no independent type check. How far native code relies on register types has not been traced, and tracing it is part of meeting the requirement. The Self-hosting interaction's "B = C compares images byte for byte" stays a check of G-113; the fixed point itself is held on executables.

**Amended 2026-12-05 by [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md).** Three passages change.

- The second Revisit-if has fired and is answered: `wzi build` writes an executable that carries the mono image as its metadata, and the portable image stays the scalar target contract, requested as ADR-0230 item 1 says, until G-138. The WIR-M image is not an output: no command writes one to a file or runs one from a file.
- The Authority interaction's `Launch::unflagged_for` serves only an image the same process just compiled from checked source. An executable's launch is computed at build from the checked source and embedded apart from its image, and a launch from an image read from a file follows ADR-0230 item 8; neither is derived from the image.
- The Decision's "the VM reads nothing from the checker" holds for crates as well once the image names a builtin by its written signature in the language table of ADR-0226; until then the decoder builds the checker's world to name builtins.

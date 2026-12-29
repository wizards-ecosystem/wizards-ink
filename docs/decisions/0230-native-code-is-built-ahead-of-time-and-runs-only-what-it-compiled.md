# ADR-0230: Native code is built ahead of time and runs only what it compiled

- Status: accepted
- Date: 2026-12-05
- Amended by: [ADR-0254](0254-the-object-target-is-independent-of-the-build-host.md) in item 6 (Cranelift object targets)
- Amended by: [ADR-0236](0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md) in items 4, 6, 9 and 10
- Amended by: [ADR-0237](0237-a-launch-is-derived-from-the-verified-image-it-runs.md) (a launch is derived from the verified image's code)
- Amends: [ADR-0012](0012-generics-in-v01.md) (polymorphic recursion keeps one erased instance),
  [ADR-0107](0107-native-optimization-follows-pointwise-proofs-and-ownership.md) (its rules at the VM
  boundary end with the hosted tier), [ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md)
  (how the portable image is requested, and until when),
  [ADR-0180](0180-two-engines-with-separate-jobs.md) items 2, 3 and 8,
  [ADR-0199](0199-two-drivers-two-budgets-one-deferred-output.md) (where `RuntimeDriver` lives, and one
  budget per runtime crate), [ADR-0214](0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md)
  (its second Revisit-if is answered, and an image never authorizes its own launch)
- Meets: [ADR-0223](0223-eight-corrections-close-the-security-audit.md) item 8's third limitation (the
  rule before any command runs an image from a file),
  [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)
  item 8 (the substrate leaves the frozen crate) and what its item 1 needs of executables

## Problem

ADR-0180 decided that `wzi build` ships native code and left the design to G-109. Nothing builds an
executable today. `wzi build [file] --output <path>` writes the portable image of ADR-0114. The native
tier is a JIT inside a VM run: it detects the host's CPU (`cranelift::native::builder` in
`native.rs`), exits to the VM for every instruction outside its set (`native/eligibility.rs`), and never
runs scopes, channels, supervision, cancellation or unwinding. The VM, native code and the image
decoder compile only inside `wizc`, and decoding an image builds the checker's `World` to name its
builtins (`vm/image.rs`). Four records wait on this one: ADR-0180 item 8 (how the image is requested),
ADR-0214's second Revisit-if (what `wzi build` emits), ADR-0223 item 8 (how a launch from an image is
authorized) and ADR-0225 item 8 (the substrate leaves the crate the seed freezes).

## Program

The Wizzy compiler, the package [`compiler/`](../../compiler): G-113 compares the executables `wzi build`
makes of it. The programs under [`benchmarks/`](../../benchmarks) and every program the corpus runner
runs are what an executable must agree with the VM on.

## Decision

**`wzi build` writes a standalone executable: the monomorphized WIR-M program compiled by Cranelift into
an object, linked against a runtime that does not depend on the checker, carrying its image as metadata
and a launch computed from the checked source. Every instruction is compiled or the build is refused.**
The owner confirmed items 1 and 5 as written on 2026-12-07.

1. **How an output is requested.** `wzi build [file] --output <path>` writes an executable.
   `--emit exe|image` names the output, and `exe` is the default; `image` is the portable image of
   ADR-0114. `--output` keeps its meaning for every output: a new path, never replacing an existing file
   or writing through an alias, written only after the whole output is built. G-138 adds the core Wasm
   module as a value when it delivers it; no value exists before its output does.
2. **The portable image.** It keeps its ADR-0114 contract and `wizrun` keeps running it, requested as
   item 1 says. It is the scalar target contract until G-138 delivers ADR-0199's core Wasm module, and the
   record that delivers G-138 retires `wizrun` and the portable image together. The WIR-M image is not an
   output: no command writes one to a file or runs one from a file.
3. **Monomorphization is in the frontend.** `vm::compile` lowers a checked program (WIR-H to WIR-M) from
   `main` over a worklist of functions and closed type arguments, each instance under its substitution, so
   register types, ownership classes and type-dependent cleanup plans are concrete, and bound and
   dictionary calls become direct calls. An instance is a function of its own that keeps the generic
   function's name and span, so panic text and stacks print as on the VM. The result, the mono image, is
   an ordinary WIR-M image, verified like any other. A function whose instances would embed one another
   without end (polymorphic recursion) keeps one erased instance that takes dictionaries, as every generic
   body runs on the VM today, and native code compiles its erased registers as values. The VM keeps
   running erased images. The Wizzy compiler monomorphizes by the same rule, since the fixed point
   compares its executables.
   Amended 2026-12-22: only the chain of callers decides. A call at the type arguments of a caller
   further up uses that instance, so a function that calls itself at its own types is never erased. A
   call at larger ones uses the erased instance, whatever else has asked for them. The chains are all
   the shortest ones from a root, and instances are visited by that distance, so neither compiler's
   order within a body decides anything. Where a call meets
   the erased instance, a function value whose types are laid out differently on the two sides is held
   in a bridge: a closure that converts the arguments, calls the original and converts its result. The
   conversions return before and after the call, so only generated frames, which the stack is sized
   for, are live during it. A channel and a task are shared, not copied, so each keeps its own layout
   and a value is converted when it is received or joined. Each pair of types that can be converted
   into each other is prepared at build time. A type whose parts have ever larger types, such as
   `struct Chain<U> { next: fn(Chain<List<U>>) -> Int }`, has no finite set of pairs, so `wzi build`
   refuses a program that converts it between type arguments (item 4).
4. **What an executable is.** Cranelift lowers the mono image through `cranelift-object` into one
   relocatable object. Every instruction of every body compiles, or `wzi build` refuses the program and
   names the instruction class and its source site; no interpreter is linked and nothing falls back at run
   time. Bodies are local symbols, and the runtime operations they call are symbols the runtime archive
   exports, the helper ABI of ADR-0225 item 6. Three data symbols carry the entry table, the mono image as
   the program's metadata (names, spans, `Locations`, cleanup plans, writebacks) and the launch record of
   item 8. At start the executable reads its image through the one decoder and verifier of ADR-0214; a
   trap or panic renders its text and stack from the image, as the VM does.
5. **The link.** The object is linked against the runtime archive by LLD, the `rust-lld` the pinned Rust
   toolchain ships, never by a linker found on the host. On Linux the archive is built for the `musl`
   target and the executable is static, with the C library and start files the Rust toolchain ships for
   that target; on Windows the link uses the MinGW libraries of the `x86_64-pc-windows-gnu` toolchain. No
   file from outside the toolchain enters a link, and the link writes no build id, path or time. A
   release toolchain carries the archives and `rust-lld` beside `wzi`. macOS, whose link needs Apple's
   SDK from the host, gets executables through a record that says how its link stays reproducible.
6. **The runtime crates.** The substrate leaves `wizc` into these crates, each with the budget
   `scripts/os_handoff_gate.py` enforces:

   ```text
   crate             holds                                          depends on
   wizir             WIR-M, image codec, verifier, RunWorld,        nothing
                     Locations
   wizexec           values, heap, builtins, RuntimeDriver,         wizir, cap-std, libc, rustix,
                     launch data and enforcement, native            windows-sys, getrandom
                     runtime helpers, the scheduler
   wizvm             the VM                                         wizir, wizexec
   wizgen            Cranelift lowering, object emission, link      wizir, wizexec, cranelift
   wizcomp           the component runtime                          wizir, wizexec, wasmtime
   wizbin            static archive: every executable's start       wizir, wizexec
   wizbin-component  static archive: wizbin and wizcomp's helpers   wizbin, wizcomp
   ```

   `wizc` keeps the frontend the seed freezes, monomorphization and launch authorization included, and
   no code generator. `RuntimeDriver` moves to `wizexec`. A program that declares a component links
   `wizbin-component`; the build chooses the archive from the program's declarations, never from a cargo
   feature, which ADR-0199 rejects as a budget. Neither archive crate has a build script. The image names
   a builtin by its written signature in the language table of ADR-0226, so decoding needs no checker.
   `wizrt`, `wizrun` and `wizcore` are unchanged.
   Amended 2026-12-22: `wizbin` depends on `wizrt` too, for the rule that ends a program whose output's
   reader has gone, which `wzi run` and `wizrun` share.
   Amended 2026-12-07: `wizexec` has an optional `serde` feature (serde and serde_json, for reports,
   replay and driver scripts) that `wizc` enables and no executable links; its default build stays
   inside this budget.
   Amended 2026-12-07: `wizvm` has the same optional `serde` feature for its coverage and fault-matrix
   reports. Until the VM reaches components through an interface in `wizexec`, `wizvm` depends on
   `wizcomp` off `wasm32`, the one edge outside its budget.
7. **One CPU baseline per target.** It is the one rustc assumes by default: x86-64 with SSE2 and nothing
   later, and AArch64 Armv8.0-A. Cranelift's flags name it; no build detects the host's CPU.
8. **Launch authority.** An executable's launch is computed at build by the Rust substrate from the
   checked source: the unflagged launch, narrowed by the `--allow` and `--deny-all` grants `wzi build`
   takes as `wzi run` does, with the bindings and components it opens under ADR-0223 item 1 and their
   digests, and the execution profile `wzi run` takes. It is embedded as the launch record, separate from
   the image, and never derived from the image. The executable's command line is the program's; it takes
   no grant at run time, and it opens only the record's bindings and components, checking each digest
   before `main`. Before any command runs a WIR-M image from a file: the source is checked and the launch
   computed from it, the image's `binding` and `component` declarations must equal the checked source's
   or the run is refused, and only the libraries of reached and granted bindings load. No command runs
   an image from a file in M4. `Launch::unflagged_for` reads a launch from an image only for one the same
   process just compiled from checked source, as the corpus runner does.
9. **Tasks.** One scheduler in `wizexec` runs VM and native tasks: the task table, ready queue, scopes,
   supervision domains, channels, cancellation and the deadlock verdict leave `impl Vm`. A native task is
   a heap continuation. An operation that cannot proceed returns at its own instruction, which runs again
   on resume as VM parking does, so no stack is switched and a task stays data. Unwinding runs the image's
   cleanup plans over either engine's registers.
10. **The hosted tier and the VM.** The JIT inside a VM run, its fallbacks and guard exits, and native
    state on VM frames are deleted once every corpus and benchmark program builds; until then they stay
    as ADR-0180 item 3 leaves them. The VM runs `wzi run`, `wzi test` and the REPL, and is the engine
    executables are compared against.
11. **Reproducible output.** One `wzi` and one source give byte-identical executables in two
    directories, on two machines of a target and under two schedule seeds. That rests on the baseline of
    item 7, symbols named by index, no debug information in M4, an object writer with no time, emission
    in an order no hash map or thread schedule decides, and the link of item 5. The runtime archives are built
    `--locked --offline` from the vendored crates, and the build log records their SHA-256, which
    ADR-0225 item 1's eleventh check compares.

## Rejected

- **The VM linked into the executable as a fallback.** A build would no longer prove that every body
  compiled, two engines would ship in every program, and a program's speed would depend on which of its
  bodies the lowering happened to cover.
- **Monomorphization as a substrate pass over erased WIR-M.** The substrate would need the type arguments
  every call was made at, which WIR-M erases (ADR-0228 rejects carrying them), and it would grow the code
  the frozen seed does not own instead of the frontend that already knows the types.
- **Refusing polymorphic recursion at build.** The checker accepts it, so an accepted program would have
  no executable.
- **A linker found on the host,** as rustc and Go's external mode use. Its version and its libraries are
  inputs the toolchain's hash does not cover, so two machines can link different bytes from one object.
- **Run-time grants on the executable's command line.** The command line belongs to the program, and a
  grant read there would be authority the build never saw.
- **wasmtime in every executable.** It would ship in the archive of every program that declares no
  component.
- **The host's CPU.** An executable would run only on machines like the one that built it, and two
  builds would differ.
- **A metadata table beside the image.** The image is already canonical and verified; a second format
  would be a second encoder for the Wizzy compiler to match.

## Interactions

- **Memory:** none in meaning. Executables share the runtime's heap with the VM, so every counter law and
  the memory budget hold as on the VM.
- **Effects:** none. Effects are checked before a program is compiled.
- **Authority:** item 8. A launch record bounds what the program asks for; like any native program, a
  modified executable is not held to it.
- **Concurrency:** item 9. Executables are compared with the VM under its FIFO schedule.
- **Tooling:** `wzi build` gains item 1's output request and `wzi run`'s grant and profile flags; the
  corpus runner gains an executable mode; `os_handoff_gate.py` names every budget of item 6.
- **Native and component boundaries:** the helper ABI is the runtime archive's exported symbols, versioned
  with the hop (ADR-0225 item 6); component programs link the second archive.
- **Self-hosting:** item 3 binds the Wizzy compiler; item 6 is ADR-0225 item 8; item 11 is what
  ADR-0225 item 1's executable checks need.

## Migration status

M4, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program changes meaning.
A script that wants the portable image requests it as item 1 says; the merge tier's portable artifact
job is one.

## Acceptance

G-109's row as written. The corpus runner's executable mode builds every corpus and benchmark program,
copies each executable to an empty directory, runs it with a cleared environment and no `wzi` on `PATH`,
and requires the VM's recorded stdout, stderr, exit code and cleanup order, concurrent programs under
FIFO included; no program is refused, which shows that no body falls back. `cargo tree` shows neither
`wizc` nor `wizvm` nor `wizgen` in `wizbin` or `wizbin-component`, `os_handoff_gate.py` passes with item
6's budgets, and the image codec, verifier, lowering and runtime are outside `wizc`. Two clean builds of
every corpus program, in two directories, are byte-identical.

## Rationale

The shape is the one OCaml's `ocamlopt` and Dart's `dart compile exe` take: the development engine and
the shipped executable are separate, and the executable carries a small runtime and no compiler. Rust,
MLton and C++ monomorphize in the frontend; Swift keeps an unspecialized generic body with runtime
metadata where it cannot specialize, which is item 3's erased instance. Go links with its own linker and
holds its toolchain to bit-for-bit rebuilds; Zig and Rust ship LLD with the toolchain, and Rust has made
`rust-lld` its default linker on `x86_64-unknown-linux-gnu`, so item 5 adds no tool the seed lacks.
Monomorphizing in the frontend keeps the substrate the seed does not freeze small, and an image as
metadata keeps one format for both compilers to write.

Sources, from prior knowledge and not re-read for this record: the OCaml manual on native-code
compilation, Dart's `dart compile` documentation, the Swift generics manifesto, Go's reproducible
toolchain posts, and the Rust release notes for the `rust-lld` default.

## Revisit if

- A measured workload is faster by a stated margin with a CPU level above item 7's baseline; the
  baseline then becomes a per-build choice recorded in the executable's identity.
- The musl allocator costs a benchmark more than its VM run gains from native code.
- Mono images grow code size enough to matter on a measured program; selective dictionary passing for
  cold generic code is then the answer ADR-0012 names.
- Reading and verifying the embedded image is a measured share of an executable's start.
- The core Wasm module of G-138 lands, which retires the portable image under item 2.

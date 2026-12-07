# ADR-0195: A native binding is a contract called through a closed shape table

- Status: accepted
- Date: 2026-11-09
- Amended by: [ADR-0200](0200-the-integrator-declares-m2-on-what-a-tier-runs.md),
  [ADR-0203](0203-eight-corrections-close-the-m2-audit.md),
  [ADR-0223](0223-eight-corrections-close-the-security-audit.md) (a library loads only for a binding the launch runs, and a symbol must be its own library's),
  [ADR-0229](0229-generated-wrappers-are-trees-with-names-no-program-can-write.md) (the wrappers are tree nodes with names no program can write),
  2026-12-07 below (a twin answers a handle with the raw handle)
- Extends: [ADR-0128](0128-there-are-two-foreign-boundaries.md) (the contract fields get written
  clauses and a runtime), [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md) (byte views
  are call-bounded), [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (guest-call
  admission inside a callback), [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) (a
  binding resource is task-bound unless its contract says `transfer yes`)
- Amends: [ADR-0056](0056-reserved-ledger.md) (`binding` is spent in item-head position; the
  `borrow` of ADR-0128's sketch reads `read`), and
  [spec/11](../spec/11-concurrency.md) lines 263-265 ("No builtin calls back into Wizzy any more")

## Problem

ADR-0128 decided that a native binding is a declared contract and a generated wrapper, reserved the
spelling, and stopped. Five things it left open cannot be left to the implementing task.

**C25, the sketch names a mode the language does not have.** ADR-0128's program (line 79) writes
`fn compress(src: borrow Bytes, level: Int32)`. Wizzy's borrowed-for-the-call mode is `read`
([spec/12](../spec/12-resources.md) lines 51-53, "passing it to a `read` parameter ... the place
stays borrowed until the call returns"), and `borrow` is no word of the language.

**C18, "C calling a Wizzy export" has no shape.** ADR-0128's acceptance and the G-077 row end in
"bidirectional C calling a Wizzy export". There is no ahead-of-time executable to be called into:
[ADR-0180](0180-two-engines-with-separate-jobs.md) item 2 leaves `wzi build` emitting the portable
image until G-109, and a Wizzy function is not a symbol anyone can link against.

**C19, "every backend" cannot hold for a native call.** The M2 text in ROADMAP.md asks its
capability rows to hold "on every backend". A body that calls native code cannot run in the tree
walker (a test-only reference), cannot lower into the portable image (a closed scalar contract,
[ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md)), and must not be compiled by the
native tier's Cranelift lowering without its own review.

**A callback is a new entry into Wizzy.** [spec/11](../spec/11-concurrency.md) lines 263-265 close the
host-stack edge: "No builtin calls back into Wizzy any more". A C library calling a Wizzy callable
while a foreign frame is live reopens it. [design/concurrency.md](../design/concurrency.md) lines 43-47
promise "dirty" calls, unpreemptible and counted, and IX-05 in
[interactions.md](../design/interactions.md) says "native calls are dirty and not cancellation
points", but nothing says what a panic or a resource limit inside the callback does to the foreign
frame beneath it. Rust 2024 `extern "C"` functions abort on unwind, so "propagate" is not available.

**The call mechanism is undecided.** Calling a `dlsym` pointer of a signature known only at run time
needs either a foreign-function interface library, generated machine code, or a closed set of
signatures known to the Rust compiler. Each has a different answer under ADR-0180 and under Miri.

## Program

[examples/v0.3/http_service.wzi](../../examples/v0.3/http_service.wzi) is the accepted program:
ADR-0128 records that a service which "ships anything compressed needs zstd". The binding it needs, in
the spellings this record decides, with the call that uses it:

```wzi no-parse
binding zstd from "libzstd" {
    abi c
    trust trusted-native
    affinity any
    twin zstd_twin
    error ZstdError

    fn compress(dst: inout Bytes, src: read Bytes, level: Int32) -> Result<Int, ZstdError>
        symbol "ZSTD_compress"
        returns size-or-error
        blocking bounded
        callbacks none
        reentrancy none
        cleanup none
}

fn pack(out: inout Bytes, body: Bytes) -> Result<Int, ZstdError> {
    zstd.compress(&out, body, 3)
}
```

`dst` and `src` each cross as a pointer and a length, so the native call takes five arguments; the
length of `out` is the capacity, and a result above it is a wrapper refusal. A callback-carrying
function adds one line, `callbacks on_row via 3 abort 1`, and a resource adds
`resource Db cleanup "sqlite3_close_v2"`.

## Decision

**A native binding is declared with `binding <name> from "<library>" { ... }`, every ADR-0128 field is a
written clause, and the compiler generates the only wrapper, which reaches native code through a closed
table of Rust `extern "C"` function-pointer shapes.** Clauses are one per line; the binding header takes
`abi c`, `trust trusted-native|opaque-native`, `affinity any|loader`, `twin <module>|none`, `error
<Enum>` (an enum with `pub fn from_code(Int64) -> <Enum>`), and any number of `resource <R> cleanup
"<symbol>"` lines, optionally ending `transfer yes`. Each `fn` takes `symbol "<sym>"`, `returns
value|status|size-or-error|handle|nullable-handle`, `blocking none|bounded|unbounded`, `callbacks
none|<param> via <n> abort <literal>`, `reentrancy none`, `cleanup none|<symbol>`, and an optional
`uses <row>`. Nothing is read from a C header. The modes are the language's own: `read T` is borrowed for
the call, `inout Bytes` is a writable region for the call, `read Bytes` and `inout Bytes` cross as a
pointer and a length, `read String` crosses as a NUL-terminated copy (an embedded NUL is a wrapper
refusal), `Option<handle>` is a nullable handle, and a binding resource is consumed only by its own
`cleanup` symbol. `binding` is a word only at the head of an item, as `raw` is a word only before a
string, so no identifier is taken. The wrapper is an ordinary checked function whose body is one primitive
`native-call(binding, fn, args)`; its evidence is `{trusted-native via <binding>}`
([ADR-0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md)), its effect row is the written `uses`
row (absent means none, as on every function), and every argument check (bounds, NUL, width, null,
reentrancy, affinity, result size) belongs to the wrapper. A violated check is a panic with the message
`native contract violated: ...`, so a supervisor can contain it
([ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md)); a C error code goes through
`E.from_code` into `Err`. The runtime table has the classes `I` (every integer width, pointer, handle
and context), `F32` and `F64`, the returns `Void`, `I`, `F32` and `F64`, at most eight arguments and at
most two floating ones, which is 417 argument shapes and four return classes generated by one macro.
Its ABI premise: on x86-64 System V, x86-64 Windows and AArch64, an integer argument narrower than a
register occupies a full register or slot and the callee reads its declared width, and floating-point
arguments travel apart from integers. The wrapper widens every integer to 64 bits by its declared
signedness before the call, so a callee that reads the register or its declared width sees one value. A
target outside those three ABIs, or a call that needs a shape outside the table, is
`error[unsupported-boundary]` with a closed reason: `shape`, `variadic`, `aggregate-by-value`,
`callback-context`, `callback-duration`, `async-canonical-abi`, or `import-kind`; it is one of the five
stop classes the M2 witness names. A callback is one static thunk per shape with a `CallbackContext`
that lives for the outer call, so a retained callback is `callback-duration`. A thunk enters Wizzy
through `[R-DIRTY]`: `Vm::enter_dirty(callable, args) -> Result<Value, Box<Panic>>` runs a Wizzy
callable to completion on the current task with no scheduler turn, no cancellation delivery and no park,
and it is lawful only for a callable whose summary has no `suspend` fact (ADR-0078's consumer-side
check; `error[callback-suspends]` otherwise). A panic or a resource limit inside it becomes the pending
fault of the outer foreign call; foreign code receives the contract's `abort` value, the thunk returns
that value without entering Wizzy again while the fault is pending, and the wrapper re-raises the stored
carrier at the call site on return, so nothing unwinds across the foreign frame. Cancellation requested
during the call is delivered at the wrapper's next checkpoint after return. At launch, after the
authority check, the loader verifies the lock's sha256 for the target triple and then opens the library
(`dlopen(RTLD_NOW | RTLD_LOCAL)` and `dlsym` through `libc` on Unix, `LoadLibraryExW` and `GetProcAddress`
through `windows-sys` with the `Win32_System_LibraryLoader` feature on Windows); a library is never
unloaded, and a digest mismatch or a missing symbol is a refusal before any native code runs (FD-14).
Under `SimulationDriver` nothing is loaded: each call dispatches to the declared `twin`, is traced as the
driver request `native(binding.fn, args-digest)`, and can be faulted as a `ScriptedFault` on
`native:<binding>.<fn>`; `twin none` is refused under simulation (IX-08), and a twin whose signatures
differ from the binding's is refused at check. "C calling a Wizzy export" means a C library invoking a
Wizzy callable through a thunk during a binding call, the only form that exists before G-109, and the
vendored `cb_export.c` fixture is its acceptance program. A body that contains a native call is
VM-only: the native tier's eligibility refuses it, the portable image refuses it by artifact version,
and the tree walker refuses it, which is what "every backend" means for these rows.

## Rejected

- **libffi, or any library that calls a pointer of a run-time signature.** The signature becomes data,
  so a wrong contract is memory corruption of any shape rather than a refusal from a closed set. Its
  hand-written assembly trampolines are unreachable under Miri, which this repository uses as the
  evidence for every `unsafe` file ([scripts/miri_scope.py](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/scripts/miri_scope.py)), and it adds a
  C build to a workspace that has none.
- **Per-signature Cranelift stubs.** [ADR-0180](0180-two-engines-with-separate-jobs.md) item 3 keeps
  generated machine code out of `wzi run`, and a stub is code a Rust callee cannot stand in for under
  Miri. The table gives the same reach with ordinary Rust, and its edge is an honest refusal.
- **Signatures and ownership read from a C header** (a `bindgen`-style step). A header states neither
  ownership, bounds, blocking, affinity nor callback duration, which are the fields ADR-0128 requires to
  be written, so inferring them would put a guess where a contract belongs.
- **Letting a callback panic unwind through C.** Rust 2024 aborts on that unwind, so the process would
  die where a supervisor could have contained the fault; the pending-fault route costs one stored
  carrier and keeps FD-02 and FD-03 true for callbacks.
- **A second mode spelling, `borrow`.** It would be a synonym for `read` that the checker, formatter and
  every tool must learn; the language already has the word.

## Interactions

- **Memory.** `read` and `inout` views are borrowed for the call and cross as pointer and length, never
  as a retained pointer ([ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md)); a binding
  resource is a linear value closed once, by its `cleanup` symbol, and is task-bound unless `transfer yes`
  ([ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md)). `read String` is copied, so no
  Wizzy storage is lent to C past the call.
- **Effects.** The wrapper's row is the written `uses` row and nothing is inferred beneath it. A callable
  passed as a callback must have no `suspend` fact, or `error[callback-suspends]`.
- **Authority.** Authority is checked before the loader runs. A binding grants what its row names and
  nothing else; the class `trusted-native` says the compiler did not prove it
  ([ADR-0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md)). Guest-call admission inside a callback
  is ordinary ([ADR-0137](0137-call-depth-is-a-declared-execution-budget.md)), and the callable is an
  ordinary value, so it holds only what it captured.
- **Concurrency.** A native call is dirty: no scheduler turn, no cancellation point inside it,
  cancellation delivered on return. `reentrancy none` refuses a nested binding call, and `affinity
  loader` refuses a call from a different OS thread than the one that loaded the library. A callback
  fault is the outer call's pending fault and reaches the owner under FD-03 after return.
- **Tooling.** The wrapper is a function in `wzi doc` with its class beside it; `wzi capabilities` and
  the query JSON carry the evidence; observation events record the call, its callbacks and its
  duration; the loader's refusal text names the library, triple and expected digest.
- **Native and component boundaries.** This record is the native one. A native crash is FD-13 and is not
  supervisable. A Rust-level panic under a thunk, which is a compiler bug, aborts the process, and the
  record says so rather than claiming containment. The component boundary is
  [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md); both use
  `[R-DIRTY]`.
- **Self-hosting.** The substrate beneath the self-hosted compiler
  ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)) is reached through
  `trusted-native` bindings; the bodies being VM-only does not bind the ahead-of-time executable of
  G-109, which must carry the shape table's contract as its own helpers.

## Migration status

Pre-baseline, landing at M2 under [ADR-0126](0126-stability-is-earned-in-stages.md). `binding` is
already an identifier in the corpus (for example `generated/selfhost/src/checker.wzi`), and an
identifier cannot begin an item today, so spending the word at the head of an item reinterprets no
compiled program: the third case of [ADR-0122](0122-the-freeze-covers-what-compiles.md) and needing no
epoch ([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). A pinned project experiences
nothing until it declares a binding. The `extern` message in the parser and the `no-unsafe` explanation
name this record beside ADR-0128.

## Acceptance

- `crates/wizc/tests/foreign_spine.rs` (retired on 2026-11-14; no tag holds it) (task C2): `enter_dirty` runs a non-suspending callable and
  refuses a suspending one at check; a panic, a resource limit, and a cancellation requested during and
  delivered after the call each end at the outer call site with the chain intact.
- `crates/wizc/tests/native_binding.rs` with `fixtures/native/{sqlite,zstd,cb_export}/` (task C3, vendored
  C with licenses, built by the harness with `cc`): SQLite open, exec and close with a row callback;
  zstd over `Bytes` with the size-or-error bound; `cb_export`; evidence on every surface. Abnormal exits:
  a C error becomes `Err`; a wrapper refusal is a panic; a callback panic is re-raised at the call site
  with its chain; a callback resource limit; cancellation delivered on return; a reentrant call refused;
  an affinity failure from a second OS thread; a digest mismatch at launch; a twin mismatch at check;
  `twin none` under simulation. Each is paired under `supervise` once
  [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) lands.
- Fuzz target `binding_contract` (the eighth): arbitrary clause text and argument vectors never reach
  the loader outside the table, and every refusal carries a closed reason.
- Miri scope: `shapes.rs`, `load.rs` and `callbacks.rs` under `crates/wizc/src/foreign/native/` join
  `FILES` in [`scripts/miri_scope.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/miri_scope.py), with Rust `extern "C"` callees reaching every `unsafe` block; the
  real-C fixtures run in the nightly `asan` job.

## Rationale

Java's foreign function API is the closest design: a restricted method, a declared layout, integrity by
default ([JEP 454](https://openjdk.org/jeps/454) and the Inside Java note "Integrity by default",
January 2025). Wizzy's version swaps the
runtime-built downcall handle for a compile-time table because the toolchain already ships Rust that
checks every entry. Rust's 2024 edition makes `unsafe extern` blocks and `safe` items promises the
compiler cannot verify
([edition guide](https://doc.rust-lang.org/edition-guide/rust-2024/unsafe-extern.html)) and aborts when a
panic leaves an `extern "C"` function
([reference](https://doc.rust-lang.org/reference/items/functions.html#unwinding)); the contract's
`abort` value and the pending fault are the same facts expressed as language semantics. Cranelift's JIT
resolves external symbols and `extern "C"`-shaped callees only
([`JITBuilder::symbol`](https://docs.rs/cranelift-jit/latest/cranelift_jit/struct.JITBuilder.html)),
which is what a table of shapes already is. Erlang's native functions are the cautionary case ADR-0128
cites: a hand-written native call crashes the node.

The table is small on purpose. Eight arguments and two floats cover SQLite and zstd, and everything
outside is an `unsupported-boundary` stop with a reason, which is the honest answer a missing shape
deserves (`tested` by the fuzz target, `specified` here). Claiming "every backend" would claim a
second implementation of an unsafe path nobody reviewed. Reading "C calling a Wizzy export" as a
callback during a call keeps the acceptance real: the program exists, passes through `enter_dirty`, and
exercises the abnormal exits.

## Revisit if

Two real libraries need a shape outside the table (aggregates by value or variadics), which would
reopen the generated-stub or libffi route with Miri reachability argued afresh; G-109 lands an
executable that C can link against, which replaces the callback reading of "C calling a Wizzy export";
or a target ABI outside the three named appears, which needs its own premise.

**Amended 2026-11-21.** A launch opens the library of a binding only when the entry reaches it and, when restricted, a `native:` grant names it, since a library's initializers are native code; a digest or symbol refusal comes before `main`, and a missing symbol is found only after its own library's initializers ran, so "a refusal before any native code runs" holds only for the bindings a launch does not run. A symbol must resolve inside the verified library itself, checked by object, or it is `native-symbol-missing` ([ADR-0223](0223-eight-corrections-close-the-security-audit.md)).

**Amended 2026-12-07.** A twin answers as the library does at the handle: its function for a `handle` or
`nullable-handle` member returns the raw handle as an `Int` (`0` for null), each `read R` parameter reaches
it as its handle `Int`, and the wrapper builds the resource from the result as it builds it from the
library's. A twin in another module cannot construct the binding's resource, which is sealed to the
binding's module, so without this no simulated run could make a native handle.

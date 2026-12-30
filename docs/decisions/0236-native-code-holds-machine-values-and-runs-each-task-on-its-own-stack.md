# ADR-0236: Native code holds machine values, calls bodies natively and runs each task on its own stack

- Status: accepted
- Date: 2026-12-12
- Amends: [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) items 4
  (what an executable carries and reads at start), 6 (`wizexec` gains `corosensei`), 9 (a native task is a
  stack, not a heap continuation) and 10 (the hosted tier is deleted now);
  [ADR-0216](0216-an-aggregate-is-one-block-and-a-list-of-scalars-is-flat-in-one-layout.md) (native code
  has its own typed layout, and the agreement law no longer binds it);
  [ADR-0228](0228-every-register-has-a-type-at-every-instruction.md) item 1 (a register's type names its
  concrete type, field and element types included)
- Completes: [ADR-0180](0180-two-engines-with-separate-jobs.md) item 3 as ADR-0230 item 10 amended it;
  nothing else in ADR-0180 changes

## Problem

Native code is machine code driving the interpreter's runtime. Every non-scalar register is a handle
into a per-task table of `NativeObject`s (`crates/wizexec/src/native/state.rs`, `objects`, `views`);
every operation on one calls a helper that converts to and from the VM's 32-byte `Value`
(`native/objects.rs` `from_value`, `state.rs` `write_object`, `take_value`); every builtin goes through
`Host::builtin` with a fresh argument vector (`native/hosted.rs` `finish_builtin`); every call to a body
that is not "direct" (`crates/wizgen/src/eligibility.rs` `direct_shape`) leaves machine code for a Rust
trampoline and re-enters through a resume switch (`native/continuation.rs` `enter_call_exit`,
`enter_call`, `restore_caller`). Every helper-calling instruction has an exit that stores all of its body's
registers, every resumable entry reloads them, direct bodies are compiled twice (`wizgen/src/lib.rs`
`compile_prepared_bodies`), and helpers re-check their operands and may answer `HELPER_FALLBACK`
(`native.rs`). This is the shape of a tier built to run regions inside a VM run, with a fallback to
bytecode (ADR-0180 item 3), now used ahead of time with no VM behind it.

Measured on the Wizzy compiler's executable (desktop WSL, one core, a profiling build; the run notes are
outside the tree): per source token of `fmt`, about 620 helper calls, 70 trampoline round trips, 100
builtin marshals and 344 allocations; of its time, the builtin bridge 27%, the trampoline 21%, collection
and field helpers 15%, the allocator 12%, count helpers 9%, generated code under 9%; 0.46 to 0.51 s at
every start decoding and verifying the embedded image, with 4.74 M allocations. Native `fmt` is 1.6 times
the VM. The compiler's object is 675 bytes of machine code per WIR-M instruction, 165.9 MB of `.text`.
An audit built all 403 buildable corpus programs with no refusal, ADR-0230 item 10's condition for
deleting the hosted tier.

The image cannot give native code what a typed layout needs. ADR-0228 item 1 erases field, element and
signature types: `Rep::List` and `Rep::Map` name no element type (`crates/wizir/src/code/types.rs`), a
projected operand derives `Owned(Any)` (`crates/wizir/src/types.rs`, `operand`), `RunStruct` holds field
names only (`crates/wizir/src/run_world.rs`), and one `StructId` serves every instance of a generic
struct. A field read can be a load at a fixed offset with no tag test only if the image says the field's
type.

## Program

[`compiler/`](../../compiler), built to an executable and run on its own sources: the format workload
(`fmt` over 74,280 tokens), `check`, and `project-image`. Every corpus program the executable sweep
builds is what an executable must agree with the VM on.

## Decision

**The hosted tier is deleted. The monomorphized image carries concrete types. A register holds a machine
scalar or a pointer to a counted object with a 16-byte header, laid out by its static type; counts are
inline; collection and text operations are typed; every body is a native function with a C calling
convention whose first result is a status; each task runs on its own reserved stack and parks by
switching stacks; failure travels as that status to the cleanup each scope already has; and an
executable reads no image at start.** The contract is `crates/wizexec/src/compiled/abi.rs`.

1. **The hosted tier.** The mode in which the VM enters compiled regions and falls back to bytecode is
   deleted with everything only it uses: eligibility classes, guards and guarded returns, region fusion,
   resume points for the VM, fallback answers, counting modes, `NativeTier`, the VM's native entry
   (`crates/wizvm/src/native.rs`), and the tests and runners that drive it. The code generator has one
   job: objects for executables. In-process execution for differential tests is the same lowering in
   Cranelift's JIT module, run by the executable's runtime; there is no second lowering.

2. **The image carries concrete types.** The image gains a type table, and a register's type becomes
   `Owned(t)` or `Lent(t)` for an entry `t`: a scalar or opaque kind as today, or `List(t)`, `Set(t)`,
   `Deque(t)`, `Heap(t)`, `Map(k, v)`, `Tuple(ts)`, `Struct(declaration, field types)`,
   `Enum(declaration, payload types per variant)`, `Function(parameter modes and types, result)` for
   `Closure` and `Callable`, `Task(t)`, `Chan(t)`. A capture declaration names its type. The verifier
   derives a projection's type from the struct, tuple, list or map entry, an element's from the
   sequence, and a builtin's result by instantiating its catalogue signature with its arguments' types,
   and refuses an image whose table lacks the instance. `Any` remains only in an erased instance
   (ADR-0230 item 3). The writer interns entries in the order its encoding first meets them, so both
   compilers write one table for one program. The format version becomes 10. This replaces ADR-0228 item
   1's "nothing finer is a type": native code now relies on more.

3. **Values and objects.** Compiled code holds each type in one form:

   | Type | Register, field, element | Object |
   | --- | --- | --- |
   | `Int`, fixed widths to 64 bits, `Float`, raw floats, `Bool` | the machine scalar at its width | none |
   | `I128`, `U128` | two words | none |
   | `Unit` | no bits | none |
   | `String` | pointer | `Text`: header, length, UTF-8 bytes; immutable |
   | `List<T>`, `Bytes` | `Sequence`: buffer pointer, start, length | `Buffer`: header, length, capacity, elements at `T`'s width |
   | struct, tuple, enum value with fields | pointer | header, fields at the layout's offsets in declared order |
   | enum variant without fields | pointer to its static object | static |
   | `Map`, `Set`, `Deque`, `Heap` | pointer | header, length, typed entries; a map and set keep insertion order with tombstones as `WzMap` does |
   | closure, function value | pointer | header, code address, captures at their types; a function, constructor or builtin reference is a static closure with none |
   | a binding shared with a non-escaping closure | pointer | cell: header, the value |
   | `Task`, `Chan`, `Fault`, `Lease`, secret | pointer | owned by the runtime; compiled code only counts and passes it |
   | a type variable in an erased instance | pointer | box: header naming the boxed type's layout, the value |

   The header is a 64-bit count, a 32-bit layout id and a 32-bit tag (an enum value's variant). The
   layout id indexes the executable's layout table: kind, size, the offsets of counted parts, a buffer's
   or table's element layout, each variant's payload map, and a resource's `close`. `Option` is an
   ordinary enum: no niche. A call between typed and erased code boxes and unboxes at the call, as Lean
   4's boxed function variants do.

4. **Counts.** A retain is a load, an add and a store on the header; a release is a load, a subtract and
   a store, with a branch to a cold block that calls `wizzy_free` at zero. A static object (a literal, a
   field-less variant, a function reference, an empty buffer) lives in the executable's writable data
   with count `1 << 62`, which no run releases to zero. Compiled code counts exactly where the
   image's `Release`, `Cleanup`, copies and moves say, and adds no count of its own; a `Lent` register is
   never counted. An object is unique when its count is 1, and a write to one that is not first calls
   `wizzy_separate`. A sequence whose buffer is unique owns it; an append past a window that ends short
   of the buffer's length first releases the unreachable tail. A slice whose element type can reach a
   channel separates instead of sharing, which ADR-0209 asks and the element type now answers statically.

5. **Allocation.** `wizzy_alloc` and `wizzy_free` keep per-thread free lists in size classes, 16-byte
   steps to 512 bytes and powers of two to 32 KiB, refilled from 64 KiB pages; larger objects go to the
   system allocator. A fixed object's class comes from its layout's size, a buffer's from its capacity
   rounded up. The VM's frame pools (`crates/wizexec/src/interp/heap.rs`, `FramePool`) do not serve
   native objects: they switch a map entry at every frame activation and key reuse by Rust type or field
   count. A last-in, first-out list gives a block freed and reallocated in one class the same memory, as
   Perceus's reuse at count one does, without bookkeeping per frame. The memory budget of ADR-0228 item
   7, which neither engine charges yet, is charged and credited there.

6. **Typed primitives and the host bridge.** Length, index, push, pop, slice, field reads and writes,
   and the like on sequences, text, maps, sets, deques and heaps are inline where they are a few loads
   and stores, with bounds and uniqueness failures in cold blocks, and otherwise direct calls to
   monomorphic entries that borrow their arguments (`wizzy_reserve`, lookups by `Int` and `String` keys,
   others by layout). Only host operations (files, network, processes, clocks, environment, randomness,
   bindings, components) use the generic bridge, `wizzy_host_call`: arguments become `Value`s, `Host::builtin`
   runs, and the result is converted back, text and bytes by copy. No bytes are shared between the VM's
   heap and native objects. The copy is linear in bytes the system call itself moves, and in the format
   workload `push`, `len`, `Int` and `pop` were 6.77 M of 7.42 M bridged builtin calls.

7. **Calls.** Every body is one function, `wizzy_body_N`, local, with the platform's C calling
   convention, so the runtime and bodies call each other directly.
   - Parameters: the task context first; a closure's body takes its closure object next, borrowed; then
     each parameter in its form of item 3.
   - Ownership: a parameter whose entry type is `Owned` belongs to the callee, which releases it; a `Lent`
     one is borrowed, kept alive and released by the caller. An `inout` argument is moved in from its
     place, and the callee returns its final value.
   - Results: an `I32` status first, then the result's form, then each `inout` parameter's final value in
     parameter order; what does not fit the convention's return registers goes through Cranelift's
     implicit return area. A non-zero status means the callee has already released or closed everything
     it owned, its owned and `inout` parameters included, and its other results are undefined.
   - Entry: a body adds 1 to the context's `depth` and calls `wizzy_depth_exceeded` past `depth_limit`;
     it subtracts 1 when it leaves. A call or a back edge decrements `fuel`; at zero, or when `interrupt`
     is set at an entry, a back edge or after a foreign call, it calls `wizzy_checkpoint`.
   - A value call loads the code address from the closure. A constant is a static slot that its first use
     fills by calling the constant's body. A bound call in an erased instance indexes a static table of
     code addresses by conformance.

8. **Tasks.** Each task, the root included, runs on its own stack, a `corosensei` coroutine
   (`MIT OR Apache-2.0`; its documentation names x86-64 and AArch64 on Linux and macOS and x86-64
   Windows with MSVC, so the `x86_64-pc-windows-gnu` target is unproven until a run there), with its
   default unwinding feature off. A stack reserves `H + D × F` bytes of address space, committed as it is touched: `D` is
   the launch profile's `max_call_depth`, `F` the largest frame of any body, which the build records, and
   `H` 64 KiB of runtime headroom above a guard page. The depth count of item 7 fires before Wizzy code
   reaches the guard page; runtime code that recurses over a nested value checks the context's `floor`
   and fails as a resource limit; foreign code that uses more than `H` reaches the guard page and ends the
   process. Live tasks are bounded by address space over the reservation and, on Linux, by
   `vm.max_map_count` at two mappings a stack (about 32,000 at the default); a spawn that cannot reserve
   fails with `ResourceLimit` `guest-memory`.
   - The scheduler runs on the thread's own stack and keeps its logic (`native/scheduler.rs`: task table,
     FIFO ready queue, scopes, domains, channels, the deadlock verdict). A turn resumes the task's
     coroutine.
   - An operation that can wait (scope exit, join, supervise, send, receive, a host wait, a yield) is a
     runtime entry that takes its fast path in place and otherwise records the wait and suspends to the
     scheduler, which resumes it with the reply or with a delivered cancellation or scope failure. Nothing
     is copied or published at a park; there are no resume points, trampoline or continuation objects.
   - Foreign frames stay on the task's stack. A binding's callback and a component import retain
     the dirty-entry rules of ADR-0195: neither may suspend or take a scheduler turn.
   - A task that is unwinding is shielded: no checkpoint delivers to it until its unwinding ends
     (ADR-0233 item 4).

9. **Unwinding by return.** Every call and every failing entry's status is tested. A non-zero status
   branches to the block for the instruction's plan (`Body.unwind`, `Program.cleanups`), emitted once per
   plan per body: it records the frame with `wizzy_trace`, releases or closes each owner newest first as
   the plan says (a pending call's argument owners first, a resource by its `close`, resources inside a
   value through the layout's map), sets aside a failing `close` with `wizzy_suppress` and goes on, and
   returns the status. `panic`, traps, a refused depth and a delivered cancellation each set the task's
   failure in a runtime entry and return `UNWINDING`. Generated code has no unwind tables; the runtime's
   own Rust panics are internal errors and abort.

10. **Start and metadata.** An executable carries no image, decodes nothing and verifies nothing at
    start: the build verified the image. What the runtime reads is data the object holds:

    | Read at run time today | Becomes |
    | --- | --- |
    | `wizir::image::decode` and the verifier (`crates/wizbin/src/lib.rs`, `load`) | nothing |
    | the facts and the entry table (`wizexec::native::facts`, `wizzy_entries`) | nothing; bodies are symbols |
    | the image's binding and component declarations (`authority/record.rs`, `decode_for_image`) | the launch record carries the libraries and artifacts; its checks against the image run at build |
    | cleanup plans, paths, writebacks, suspended plans (`native/cleanup.rs`, `continuation.rs`, `native.rs`) | compiled into call sites and unwind blocks |
    | strings, numbers, format specs, captures, decompositions (`native/hosted.rs`) | static objects and immediates |
    | constants and closure bodies (`continuation.rs`) | static slots and code addresses |
    | body names, spans and `Locations` for panic and fault text (`native/scheduler.rs`, `interp/report.rs`) | `wizzy_sites` (per site: function, module, line, column, computed at build) and `wizzy_names` |
    | the world's struct, enum, field and variant names, and the prelude's enums the runtime builds | `wizzy_names` and well-known entries of `wizzy_layouts` |
    | builtin declarations for the bridge | the builtin id and its parameter layouts at each `wizzy_host_call` site |
    | bound and dictionary call tables | static tables of code addresses |

    The object's C `main` passes `argc`, `argv` and the address of `wizzy_layouts`, `wizzy_names`,
    `wizzy_sites` and `wizzy_launch` to the runtime archive's start.

11. **Counters.** ADR-0216's agreement law no longer binds native code, whose layouts differ by design.
    Its balance law does: the allocator counts allocations and frees, and a corpus run through the
    in-process loader of item 1 ends with them equal.

12. **The VM.** It keeps `Value`, its heap and its frame pools; its speed is not this record's concern.
    Once executables come from this design, the tests that run the Wizzy compiler on the VM run its
    executable.

**Amended 2026-12-12 (item 2, as built).** The image is a trust boundary and its typing is sound by
construction: if the verifier accepts an image, every register at every reachable instruction holds a
value of exactly the type the typing gives it, whoever wrote the image.

- *Types.* `Int`, `Float`, fixed and raw domains, `Bool`, `Unit`, `String`, `Bytes`, `List`, `Map`,
  `Set`, `Deque`, `Heap`, `Task`, `Chan`, `Tuple`, a struct or enum instance named by its declaration
  and type arguments (the world gives each declaration's field and payload types over its
  parameters), `Callable` and `Closure` of parameter types and a result, `Param(i)`, `Dict(interface,
  arguments then Self)`, and `Never`, which no value has. There is no `Any`. A closure type is only
  ever a register's own type, never part of another.
- *Order.* `t <= u` when they are equal, `t` is `Never`, or `t` is the closure of `u`'s signature,
  which every engine represents as `u`; nothing is covariant. Frames join by the same rule and make
  anything else `Void`. An inout place's type equals its parameter's.
- *Generic code is typed once* (Kennedy and Syme, "Design and Implementation of Generics for the .NET
  CLR", PLDI 2001; Morrisett, Walker, Crary and Glew, "From System F to Typed Assembly Language",
  1999): a body declares how many type parameters its types name (a closure's and default's are its
  function's), and inside it `Param(i)` is abstract, equal only to itself. A call into it, a builtin
  call and a constructor call are checked by instantiation: one first-order matcher binds the callee's
  variables from the argument types and gives the result at that binding.
- *Annotations instantiate and never downcast.* Where the operands leave a result's variable unbound
  (`None`, empty collections, `Err(e)`'s success type, a generic function, builtin, constructor or
  variant used as a value, a default argument, a call whose variable is only in its result, a
  dictionary whose conformance generic no bound fixes), the image's annotation names the instance and
  the verifier checks that it is one; anywhere else an annotation is refused. Each of these values is
  built without reading anything of the variable's type, so by parametricity it is a value of every
  instance.
- *Every write is typed.* A path write, a tuple leaf, a store into a capture, a closure's captures
  (a shared cell exactly, a copy within), a map key, an argument and a writeback; a cell register has
  one declared type for the frame's life.
- *What remains dynamic.* A dictionary is a typed value: `Dictionary(conformance, bounds...)` builds
  `Dict(interface, the conformance's arguments)` from the conformance table, a bound call takes the
  requirement's types at the dictionary's arguments, and each arm is checked once against its
  conformance. An enum payload is projected as `Payload(variant, field)` and every engine checks the
  value's variant there, since a value's variant is known only as it runs; that check is the one
  thing an engine still checks. Native code emits it as one compare on the header's tag.
- *Bounds.* Type nesting is at most 128, type parameter counts at most 256, instantiation and matching
  visit each table entry once, so verification is linear in the image.

**Amended 2026-12-22 (item 2, order).** A register whose closure type comes from a `fn` literal can be
lent to an `inout` parameter of that closure's signature. The rule that an inout place's type equals its
parameter's refused the valid program
`var step: fn() uses io = fn() { print("a") }` followed by `swap(&step)`, in both compilers. For the call,
a register lent whole counts as the function type of its closure's signature, and it has that type
afterwards, because the callee may have written any function value of that type there. A part of a value
and a cell keep the equality, since neither can have a closure type.

The verifier proves this in one forward pass per body; in test and fuzz builds the VM checks every
register an instruction writes against its type, as WebAssembly engines fuzz validators against
interpreters. A frame may say no path reaches it; the verifier checks every other instruction. The
format version is 12; it precedes the compiler-of-record freeze and needs no hop.

## Rejected

- **Reshaping the existing tier in place, the object model first behind the existing call machinery.**
  The side table, slot tags, continuation frames, cleanup and writebacks all read registers as `Value`s
  (`native/cleanup.rs`, `continuation.rs`, `hosted.rs`, `state.rs`); each would be rewritten once for
  raw pointers and again for native frames. The new lowering and runtime are built in their own modules
  and replace the old tier in one landing.
- **A tag in every field and element** (a kind byte and a payload, as `Value` is) instead of a typed
  image. It keeps a test on every read the verifier could have proved, and 16 bytes for an 8-byte field.
- **Wasmtime's fiber.** `wasmtime-internal-fiber` 50.0.4 is Apache-2.0 with the LLVM exception, which fits,
  and covers the platforms, but it describes itself as internal, pins `wasmtime-environ` exactly and builds
  C on Windows; it would put `wasmtime-environ` in every executable, which ADR-0230 rejects for
  `wasmtime`.
- **A stack switch written here in assembly.** It would restate what `corosensei` maintains: the saved
  registers of each calling convention and Windows' thread-block stack bounds.
- **Copying frames at a park,** today's staged frames and the profile's suggested middle step. It keeps
  resume points and publication in every body that might park, and a foreign frame can never be copied.
- **Growable stacks,** as Go copies them. Moving a stack needs a map of every pointer into it; out of
  scope here.
- **Unwind tables or `setjmp`.** Tables cost size and a personality routine and cannot run Wizzy's
  cleanup plans without a landing pad per plan, which is the branch this record emits anyway.
- **Sharing text and bytes storage between the VM's heap and native objects.** It would put a second
  allocation and an indirection in every native string to save a copy beside a system call.
- **The VM's frame pools for native objects.** Item 5.

## Interactions

- **Memory:** no program changes meaning. A string is one allocation, a field its width, a struct no
  longer 32 bytes per field. The agreement law is retired for native code; balance stays (item 11).
- **Effects:** none.
- **Authority:** the launch record carries the binding libraries and component artifacts it already
  decided; nothing reads them from an image.
- **Concurrency:** one thread and the FIFO schedule, as today. A task is a stack; PCT schedules run
  through the in-process loader.
- **Tooling:** `wzi build` is unchanged and its executables lose the embedded image (23 MB for the
  compiler). `--emit image` is unchanged.
- **Native and component boundaries:** callbacks and component calls run on the caller's task stack.
  This representation does not relax dirty-entry restrictions: known suspending callbacks are refused
  statically, and forwarded callables are refused if they spawn, supervise or try to park. `wasmtime` stays only in `wizbin-component`.
- **Self-hosting:** item 2 changes the image both compilers write; their images must stay identical,
  and the fixed point compares executables built by this design.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program changes meaning,
output, panic text or cleanup order. The image format becomes 10; the hop it forces under ADR-0225
item 6 is recorded with the change that lands it.

## Acceptance

The executable sweep (`every_executable_behaves_as_the_vm`) builds every buildable corpus program with no
refusal and agrees with the VM; the three-generation bootstrap gives byte-identical B and C; a corpus run
through the in-process loader is balanced. Reported with the landing, against the numbers above, as
information under [ADR-0176](0176-performance-numbers-are-information-not-doors.md): bytes of machine code
per WIR-M instruction, runtime entry calls and allocations per token of `fmt`, trampoline round trips
(none), and start-up time.

## Rationale

The object model is Lean 4's (`lean.h`: one header, inline `lean_inc_ref` and an out-of-line free at
zero, boxed variants for polymorphic code) and Koka's Perceus (Reinking et al., PLDI 2021): precise
counts at the places ownership analysis chose, borrowed parameters (Ullrich and de Moura, "Counting
Immutable Beans", IFL 2019), and in-place update at count one. Unboxed scalars and direct pointers are
OCaml's; Swift's guaranteed, owned and `inout` conventions are item 7's. Inline fast paths with cold
libcalls are how Wasmtime's Cranelift producers lower heap operations. Stacks per task are Go's
goroutines, Lua's coroutines and OCaml 5's fibers (Sivaramakrishnan et al., PLDI 2021); a depth check at
entry stands where Go checks its stack guard. Failure as a returned status is Swift's error convention
and Zig's error unions, which keep cleanup ordinary code. Size-class free lists are mimalloc's and Lean's
small-object allocator. The typed image is what ADR-0216 named as the condition for typed fields; the
monomorphizing frontend already knows the types and drops them when it writes the image.

Sources, from prior knowledge and not re-read for this record, except the two crates' manifests and the
measurements cited, which were read on 2026-12-12.

## Revisit if

- Programs need more live tasks than the reservation allows, or `F × D` is too large for a workload:
  growable stacks, with the stack maps they need.
- Tasks run on several threads: counts on shared objects, and static objects written by plain stores,
  need atomics or a check (Lean's thread-shared counts, CPython's immortal objects).
- The bridge's copy is a measured share of a host-bound workload.
- Allocation still dominates a profile: Perceus's static reuse tokens, or ADR-0216's regions.
- Niches for options of objects, or flat lists of structs, measured against this layout (ADR-0216's
  revisit, which the typed image now permits).
- An erased instance sits on a measured hot path.

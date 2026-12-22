# ADR-0228: Every register has a type at every instruction, and the verifier checks every operand

- Status: accepted
- Date: 2026-11-29
- Amended by: [ADR-0236](0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md) in item 1 (the image's types are concrete)
- Amends: [ADR-0214](0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md)
  (format version 9: register types replace the scalar annotations, and the image is no longer
  trusted as far as types go), [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (a
  second guest execution budget, memory)
- Meets: [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)
  item 7 (typed register verification before the Wizzy compiler is the compiler of record)

## Problem

The WIR-M verifier checks a register's representation only where its dataflow can derive one, and
it takes an unknown representation, or a scalar annotation it cannot confirm, as correct
(`verify/representations.rs`, `compatible` admits `UNKNOWN`). An image is input from a compiler the
substrate does not otherwise check, and from G-113 on, the Wizzy compiler's. One-field mutants of
the corpus's images that the verifier accepts reach `unreachable!`, an index out of range or a
memory fault in an engine: in the sweep over every program at 128 mutants each, 58 of 13,667
accepted mutants, in about 20 classes, one of them a SIGSEGV in native code; on format 2, the
commit sample's 216 mutants give 84 accepted and 12 broken, 11 of them an operand pointed at a
register of another kind and one a `Return` turned into an instruction that falls off the body's
end. A mutant that points an integer,
boolean, call or projection operand at a register of another kind, swaps a callee for one with
other parameter kinds, retargets a writeback or adds a scalar annotation is accepted. Making the
existing check strict refuses 398 corpus programs, because the image does not carry what it would
need.

Three further gaps share the cause. The facts an instruction has about its registers (what it
reads, consumes, writes and clobbers) are written separately in the verifier's passes, the release
plan, native dataflow and the codec, and four times one pass described an instruction differently
from another. The opcode numbers are written by hand twice, in `image/read.rs` and
`image/write.rs`. And a running program has no memory budget, so a hostile image, or an ordinary
program, can exhaust its host.

## Program

The corpus's images and their one-field mutants: every mutant the verifier accepts runs on the VM
under a fuel bound and on native code with no host panic, internal error or memory fault. The check
that runs them lands with the verifier that makes it hold.

## Decision

**A type is a representation the engines distinguish. The image declares each register's type at
the entry of every body and at every instruction control can reach other than by falling through;
the verifier computes the type at every other instruction in one forward pass and checks every
operand of every instruction against it. Where erasure leaves a value's representation unknown to
the verifier, the image states the narrower type and the engine checks it as it writes the
register.**

1. **The types.** A representation is a `Value` kind, the discriminant both engines dispatch on
   (`interp/value.rs`), with the refinements the engines index by:

   ```text
   Rep   = Int | Float | Fixed(IntKind) | Raw(FloatKind) | Bool | Unit
         | Str | Bytes | Secret | List | Map | Set | Deque | Heap
         | Tuple(arity) | Struct(StructId) | Enum(EnumId)
         | Closure | Callable | Task | Chan | Fault | Lease
         | Any
   Type  = Void | Owned(Rep) | Lent(Rep)
   ```

   - The scalar kinds are the slots the VM keeps unboxed (`Slot::Int`, `Float`, `Bool`, `Unit`) and
     native code keeps in machine registers. `Fixed` and `Raw` carry their width, which arithmetic
     and the native lowering specialise on.
   - `Tuple`, `Struct` and `Enum` carry what a field index is checked against: the arity, or the
     declaration whose field and variant counts the image's world holds. `Decompose` and the field
     projections index a block by them.
   - `Callable` is a function value of any of the five callable kinds (`Fn`, `Builtin`, a struct or
     variant constructor, `Closure`); a value call dispatches among them as today. `Closure` is the
     one of them `Spawn` and `Supervise` take, which both engines run without checking its kind.
   - `Task`, `Chan`, `Fault` and `Lease` are what the scheduler, channel, supervision and lease
     builtins take without checking. A resource handle is the `Struct` whose declaration names its
     `close`. A conformance dictionary is the block its conformance table builds; the bound call
     checks its contents, as ADR-0222 specifies.
   - `Any` is a value of some kind, which an instruction may take only where it reads no more than
     that: moving, copying, releasing, storing, passing to an `Any` parameter, rendering, comparing
     through a dictionary call, or a builtin whose parameter is a type variable. `Any` is not
     "unknown is fine": an operand that needs a kind refuses `Any`.
   - `Void` is a register that holds nothing readable: never written, moved out, consumed or
     clobbered. `Lent` is a register that borrows a value its frame does not own (a `Mode::Borrow`
     result, a `read` parameter): the engines keep it as `Slot::Borrowed` or a borrowed block tag and
     never release or move it. `Owned` is every other value.

   Order: `Void` is the top; `Owned(r) ⊑ Owned(s)` and `Lent(r) ⊑ Lent(s)` when `r ⊑ s`; `Closure ⊑ Callable`;
   every `Rep` is below `Any`; nothing else is related. A list's element layout (flat scalars or values)
   is not a type: both engines read it from the list itself.

   Nothing finer is a type, because no engine relies on more: the language's types (a struct's
   field types, a list's element type, a function's signature) are erased in WIR-M, and the engines
   check what the image cannot say. This list is derived from the engines' unchecked sites (every
   `unreachable!`, `expect`, unchecked index and trusted memory access on a path an image reaches),
   which the acceptance below enumerates; if a site relies on a fact this lattice does not state,
   the lattice is wrong, not the site.

2. **Where types live in the image.** Each body carries, in place of the five annotations format 2
   carries (`scalar`, `scalar_types`, `scalar_results`, `block_fields`, `result_scalar`):
   - `entry`: the type of each parameter register and, in a session `main`, each persistent
     register; every other register enters as `Void`;
   - `captures`: each capture declaration's `Rep`, beside its storage and ownership;
   - `result`: the `Rep` every `Return` delivers;
   - `narrowings`: a list of `(instruction, Rep)` in instruction order, at most one per instruction,
     for an instruction whose result the verifier derives as `Any`;
   - `frames`: a list of `(instruction, [(register, Type)])` in instruction order, one for every
     instruction that is a branch target or follows an instruction with no fall-through, naming
     every register whose type there is not `Void`, in register order.

   A `Rep` is one tag byte, followed by the width byte for `Fixed` and `Raw` and the 4-byte arity or
   declaration for `Tuple`, `Struct` and `Enum`. A `Type` is one byte (`Void`, `Owned`, `Lent`)
   followed by its `Rep`. Each builtin's parameter and result `Rep`s are not in the image: they are
   the toolchain catalogue's, derived by one function from the builtin's declared signature, a type
   variable becoming `Any`, and an image names a builtin by its signature already.

3. **The verification algorithm.** For each body, one pass in instruction order over a state of one
   `Type` per register:
   - Start from `entry`.
   - At an instruction with a frame: if the previous instruction falls through to it, require the
     state `⊑` the frame; then the state becomes the frame. An instruction after one with no
     fall-through that has no frame is refused.
   - At each instruction, from its effects (item 4): require every read register's type to satisfy
     the operand's requirement (an `Owned` or `Lent` of the required `Rep`, or of any `Rep` where the
     operand takes `Any`; a consumed operand requires `Owned`); set every consumed and clobbered
     register to `Void`; set every written register to the result the instruction derives from its
     operands and the program's tables, or, when that is `Any` and the instruction has a narrowing,
     to the narrowing's `Rep`. A narrowing where the derived result is not `Any` is refused.
   - At each branch, require a frame at its target and the state after the instruction `⊑` it.
   - At a `Return`, require its operand to satisfy `result`. The last instruction of a body has no
     fall-through.

   Calls check their window against the callee where the callee is known: a function, a default, a
   dictionary call's function, a constructor (whose fields take `Any`), or a builtin (its catalogue
   `Rep`s). The result is the callee's `result`. A bound call's arms and a value call's callee are
   chosen at run time: their arguments are checked as `Any` (the erased parameters), and their
   callee's entry checks each argument it receives against its `entry` (item 6). A writeback into a
   register narrower than the callee's parameter is a narrowing of the call.

   The pass reads each instruction's operands once, each frame entry once, and resets on a frame
   only the registers written since the previous one, so its work is linear in the instructions'
   operands, the frames' entries and the registers: no fixpoint, no iteration, no per-join copy of
   the whole state. The decoder charges that work to the verifier's cell budget instead of the
   instructions-times-registers charge, which stays only for the passes that remain dataflow
   (ownership, places, borrows). The same pass records, for each register, the one `Rep` it holds
   wherever it is not `Void`, when it has one; native code and the VM's scalar paths take that from
   the verifier instead of reading an annotation the image could forge.

   The initialization pass's `initialized` and `borrowed` sets are the frames' `Void` and `Lent`:
   that pass reads them from the type pass instead of computing and joining them, and keeps its own
   dataflow only for what frames do not state (borrow provenance, cell-ness, place holes), bounded by
   the existing charge.

4. **One definition of each instruction's effects.** `vm/code.rs` defines `Op` once, through one
   table that gives each instruction its opcode number, its operands in encoding order, and its
   effects: the registers it reads with each operand's requirement, the registers it borrows from,
   consumes and writes with each result's derivation, and the window a call clobbers past its
   arguments. The image reader and writer encode an instruction from that table; the verifier's
   type, initialization, places and ownership passes, the release plan and liveness in
   `vm/memory`, scalar propagation, and native dataflow (`release_consumed`, `kills`) read the
   effects from it. Each pass keeps only what is its own: provenance, ownership classes, holes,
   payloads. A new instruction is one row; an instruction cannot be read, consumed or encoded
   differently in two places.

5. **What the engines keep.** No engine has a reachable `unreachable!`, `expect`, unchecked index,
   unchecked cast or trusted memory access on a path a verified image can take. Each site is one of:
   - sound by a verifier rule, stated in a one-line `SAFETY:` or invariant comment naming the rule;
   - a check the engine already makes (a value call's dispatch, a list's layout, a dictionary's
     contents, a field's kind byte in native code), raising the defined failure of item 6;
   - removed because the verifier now refuses what reached it.

6. **The checks erasure leaves to the engines.** A narrowing, a value call's or bound arm's entry,
   a session `main`'s persistent register on re-entry, and a writeback narrower than its parameter
   are checked by the engine as it writes the register: the VM compares the value's kind with the
   declared `Rep` (it dispatches on that kind there already), native code compares the kind byte or
   tag of the value it receives, as its in-place field loads do today. A mismatch is the failure the
   existing malformed-image traps raise (ADR-0222's "invalid WIR dictionary"): a panic at the
   instruction's site, here "invalid WIR value: expected `<rep>`". No WIR instruction is added, so
   the VM's executed instruction count does not change.

7. **The memory budget.** An execution declares one immutable maximum of guest memory in bytes, in
   the launch profile beside the call-depth limit (`ExecutionProfile::max_memory`, CLI
   `--max-memory N` on `wzi run`, `wzi test` and `wzi repl`). It is charged when the runtime takes
   memory for the guest and credited when it gives it back: a heap node or block at its layout's
   size, a list's, string's, map's, set's, deque's or heap's storage at its capacity, and a task's
   stack and register frames. A charge that would pass the limit fails as `ResourceLimit` with
   `budget: "guest-memory"`, `limit`, and `attempted` the bytes the charge would have made live, row
   FD-08, exactly as the call-depth budget fails ([chapter 7](../spec/07-errors.md#guest-call-depth-budget)):
   a `supervise` around the task receives it as `FaultKind.ResourceLimit`, the root ends with status
   1, and replay records the limit. Both engines charge through the one runtime allocation path they
   share. The default is 2 GiB (2,147,483,648 bytes); a host may choose less, and a host allocation
   failure below the limit stays FD-07. The mutate-then-run check runs under a small budget, so its
   sweep ends in the process instead of at the queue's address-space cap.

8. **The format version becomes 9.** Format 8 is on `main` and `m3-int`, and its seeds are in the
   fuzz corpus, though no released toolchain reads it. The version names one layout and the decoder
   refuses one it does not know (ADR-0214), so format-8 bytes are refused rather than read under a
   layout that moved every body field after `captures`. No tool reads an image from a file, so
   nothing else migrates; the fuzz seeds are written again. No image the Wizzy compiler built exists
   yet, so this change needs no hop record; from G-113 on, a format version change forces one
   (ADR-0225 item 6).

9. **What a compiler emits.** Stage 0 and the Wizzy compiler emit, for every body, `entry`,
   `captures`' `Rep`s, `result`, a narrowing at every instruction whose derived result is `Any` and
   whose source type has a narrower `Rep` (a projection, an element, a generic or value call's
   result), and a frame at every instruction item 2 names. A compiler computes frames as javac and
   ASM's `COMPUTE_FRAMES` do: one forward pass over its emitted code joining incoming states, where a
   register whose types disagree at a join is `Void` there; it never needs the verifier's answer.

   Amended 2026-12-07: a join is the least upper bound in the order of item 1, as the JVM's join is.
   `Owned(Int)` with `Owned(Str)` is `Owned(Any)`, a register that may still be moved, copied and
   released but that no kind-requiring operand accepts; `Void` is what has no upper bound below the
   top: `Owned` against `Lent`, and a register initialized on one path against one that is not.
   The Wizzy compiler's encoder writes these fields as it writes the rest of the image, and B equal
   to C compares them.

## Rejected

- **One type per register for the whole body**, as WebAssembly declares its locals. The compiler
  allocates temporaries in a stack and a call's arguments in a run of consecutive registers, so one
  register holds an argument of each callee's parameter type in turn. A type per register would
  need a fresh window per call and a temporary per type, growing every frame, for the sake of a
  check frames make just as linear.
- **Inference with no frames**, today's dataflow or the eBPF verifier's path exploration. A join
  must either guess (today's `UNKNOWN`) or iterate to a fixpoint, whose cost the decoder now caps as
  instructions times registers; eBPF bounds its exploration by a complexity limit, so its verdict
  depends on the limit. The JVM moved from inference to stack map frames (JSR 202) for the same
  reason: the producer knows the types, so the verifier only checks them.
- **The language's types in the image**, generic instantiations included, as the CLR's metadata and
  the JVM's class types carry. WIR-M is erased and the engines rely on representations only; the
  image would carry type arguments no engine reads, every call would carry its instantiation, and
  the verifier would substitute through them, for checks an engine already makes at the points
  erasure leaves (item 6).
- **Every engine checks every operand**, making each `unreachable!` a trap. Native code specialises
  scalar registers and would test a tag on every arithmetic operation, and a typing defect in the
  Wizzy compiler would surface as a trap in some run rather than a refusal of its image.
- **The memory budget in a global allocator.** An allocator cannot fail into a defined outcome, it
  would count the compiler and host along with the guest, and a library cannot install one.

## Interactions

- **Memory:** a verified image's register kinds are proven, so native code's specialisation on them
  is memory safe; ADR-0225 item 7's route from a typing defect to memory unsafety closes. The memory
  budget bounds what a guest can hold.
- **Effects, authority:** none.
- **Concurrency:** a task's stack and frames are charged to the execution's budget; a child's
  `ResourceLimit` propagates as call depth's does.
- **Tooling:** the mutate-then-run check, its ignored sweep, and the `wirm_image` fuzz target hold
  item 5 with every mutation class.
- **Native and component boundaries:** native code reads register kinds from the verifier. The
  component fuel budget is unchanged.
- **Self-hosting:** item 9 is what the Wizzy compiler's encoder writes; a format version change
  forces a hop (ADR-0225 item 6).

## Migration status

M4, compiler-internal, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No
program changes meaning. A program that holds more than 2 GiB of guest memory now fails with a
resource limit instead of growing until the host stops it.

## Acceptance

The mutate-then-run check's commit sample and its full ignored sweep pass with every mutation class.
Every corpus program verifies and runs with unchanged output. Instruction and retain counts on the
lexer, json and the Are We Fast Yet total are unchanged or lower. On the same workloads the
number of item 6 checks executed is reported, narrowings, value-call and bound-arm entry checks and
writebacks counted separately, and the memory budget's operations on the allocation path are
counted (one add and one compare per charge, nothing per instruction). The peak guest memory of
every corpus, example, Exercism and benchmark program, and of the Wizzy compiler compiling itself,
is measured, and the largest is recorded here beside the default. The engine sweeps by name pass. A
list of every engine site item 5 covers, each with the rule or check that makes it sound, is
retained with the change's evidence. STATUS.md's entries that the verifier does not check register
types and that a run has no memory budget are removed.

## Rationale

The JVM's type-checking verifier (JVMS §4.10.1, Java 6 onward) checks a method in one linear pass
against stack map frames the compiler writes at every branch target and after every unconditional
transfer; the earlier inference verifier iterated to a fixpoint and was slower and harder to trust.
WebAssembly validation is one pass because locals have declared types and structured control gives
every join a declared block type; WIR-M's control is unstructured, so frames carry what block types
carry there. The eBPF verifier tracks a type per register per path and prunes by state equivalence,
which needs a complexity limit to terminate. Frames take the JVM's shape on WIR-M's registers, with
`Void` where the JVM writes `top`, and keep the verifier a checker rather than an inferrer.

Sources, from prior knowledge and not re-read for this record: the Java Virtual Machine
Specification, §4.7.4 (`StackMapTable`) and §4.10.1 (verification by type checking); the
WebAssembly core specification's validation algorithm (appendix); the Linux kernel's eBPF verifier
documentation; ASM's `ClassWriter.COMPUTE_FRAMES`.

## Revisit if

- An engine site relies on a fact the lattice does not state.
- A compiler cannot emit a frame without making a register `Void` that a later instruction reads,
  which would mean the code is not typeable by frames.
- The checks of item 6 show in a measured workload. The per-call entry checks would then give way to
  a callable representation that carries its parameters' and result's representations, so a value
  call is checked once, where the callable is narrowed, instead of at every call.

**Amended 2026-12-07 (item 4).** The table is `crates/wizir/src/instructions.toml`, which both
compilers read (ADR-0226's amendment of the same date gives its shape), and `wizir::code` generates
`Op` and `Op::effects` from it. Each row's `result` states the type its write gives, so stage 0's
type pass (`wizir::types`, through the generated `Op::result_rule`) and the Wizzy compiler's frame
pass read one rule per instruction.

**Amended 2026-12-12 (item 8).** Starting in version 10, the writers and verifier derive direct
builtin call results from the declared signature and apply item 3 to their narrowings. Version 9
writers could emit narrowings that this rule refuses, so the decoder refuses that version at the
header. This change precedes the compiler-of-record freeze and requires no bootstrap hop.

**Amended 2026-12-21 (item 7).** An implicit `close` enters at the limit, so its frame is not charged
to it. The VM counts those frames apart and refuses one that would take them past the limit plus
64 KiB, as `guest-memory`. Native code runs a close that found no room on the reserved stack once the
stack has unwound, and refuses one whose nest has done so once for each 32 KiB of the same bound. A
host resource's release is never refused, because it runs no guest code.
Without those bounds a `close` that creates another resource in its own cleanup grew the VM's memory
until the host stopped it, and ran for ever in native code while its suppressed failures grew.

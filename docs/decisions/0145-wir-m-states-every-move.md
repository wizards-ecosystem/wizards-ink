# ADR-0145: WIR-M states every move

- Status: accepted
- Amended by: [ADR-0209](0209-observable-cleanup-is-lexical.md) (the last use of a value that may reach a channel never becomes a transfer; its release keeps it to its block's end when, at run time, it reaches one, as ADR-0209's note of 2026-11-21 says)
- Amended by: [ADR-0147](0147-an-abnormal-exit-plan-follows-the-frame.md) (section 7, the
  fifth bullet of section 8, migration step 1 and acceptance: a call holds one plan before
  it dispatches and another after, and a writeback names its return plan)
- Amended on 2026-12-22 by the note at its end: a REPL entry also keeps each retained local's type,
  what each function value calls and what the ids in a kept value name (section 6)
- Date: 2026-09-13
- Extends: [ADR-0086](0086-native-execution-holds-the-performance-gate.md), the sentence
  "The native tier consumes the same ownership-explicit WIR-M as the VM": this record
  defines what ownership-explicit means
- Extends: [ADR-0107](0107-native-optimization-follows-pointwise-proofs-and-ownership.md),
  the first decision bullet (an instruction-aligned result fact kept aligned through every
  memory rewrite): ownership class becomes a fact of the same kind and replaces register
  resource masks
- Extends: [ADR-0082](0082-linearity-is-structural.md), **One unwind protocol**, the
  sentence "The VM and tree walker implement the same protocol as explicit machine state":
  the VM's plans for that protocol become program data
- Extends: [ADR-0115](0115-portable-images-are-verified-and-budgeted.md), **Revisit if**,
  "Changing type or import encodings requires an explicit artifact-version decision": this
  record makes that decision, and version 1 does not change
- Reaffirms: ADR-0082's "No second move syntax is added: the type determines whether an
  ordinary value use copies or moves"; [ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md)'s
  closed portable set; [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md)'s
  explicit pending argument owner on a refused call
- Supersedes: none

## Problem

[G-023](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) fixes a
validation ladder whose first rung adds owner disposition and scope and cleanup balance to
the bytecode validator, and requires that validator to be an independent check of WIR-M
rather than a restatement of the producer. WIR-M is the register `Program`/`Op`
representation in `crates/wizc/src/vm/code.rs` after the ownership pass
([pipeline](../design/compiler-architecture.md#pipeline-and-ir-levels)). Two validator
tasks at base `0f3049a` stopped on the same root cause: **WIR-M does not say where
ownership moves**, so a checker that refuses to trust the producer cannot decide whether a
value was copied or transferred, whether every owner was disposed exactly once, or whether a
cleanup plan names exactly what is live.

The current representation hides moves in five places.

**A read does not say whether it copies or transfers.** Bytecode is first emitted "with
explicit duplicates" and the ownership pass "turns the last use of an owned value into a
transfer" (`vm/memory.rs:1-6`). A local read lowers to `Load` (`vm/compile.rs:879`). The
pass rewrites `Load` to `TakeLoad` only when the slot is dead, is not a parameter, a cell, a
cleanup slot, an unwind-owned slot or a borrowed root (`vm/memory.rs:87-96`). A
source-level move, where the checker ends a place's ownership, is therefore spelled exactly
like a copy. The one place lowering distinguishes them is argument seating, which emits
`Move` instead of `Dup` only when a pending-call plan names the source
(`vm/compile/call_plans.rs:38-44`); the `Load` that filled that source is still a copy.

**Partial moves are indistinguishable from copies.** A field read lowers to a temporary of
the whole base followed by `Project` (`vm/compile/expr.rs:29-32`), and the pass turns a
projection from a dead temporary into `TakeProject` (`vm/memory.rs:106-108`). At run time
`TakeProject` consumes the temporary and returns the field, cloning it when the aggregate is
shared (`vm/exec.rs:2162-2163`, `interp/value.rs:999-1011`). So `p.second` in
`swap_pair`, which moves a payload out of `p`, and `p.first` read from a `Pair<Int, Int>`,
which copies one, are the same two instructions. The only record that a path left its
owner is the `moved` list on a `CleanupDrop` (`vm/code.rs:63-67`), which cleanup uses to
skip those paths (`interp/value.rs:564-581`).

**Destructuring and consuming iteration end ownership with no instruction.** Pattern
decomposition emits plain `Project` for every component in both test and bind mode
(`vm/compile/patterns.rs:69-72`). A `for` over a linear iterable emits `IterTake` from the
checker's iteration slot (`vm/compile/loops.rs:109-110`, `142-148`), which leaves a `Unit`
hole in the collection (`interp/value.rs:986-997`); the collection itself is never named by
any instruction as consumed.

**Resource masks describe types, not owners.** A register's resource bit is set from the
type of the last expression lowered into it or copied into it (`vm/compile/expr.rs:7-8`,
`vm/compile.rs:400-426`, `603-619`) and is never cleared when the value is moved out or
released. The field is documented as registers that "may hold a structural resource"
(`vm/code.rs:325-329`).

**Abnormal-exit plans live outside the program.** What a panic at an instruction leaves
live is the checker's `unwind_drops`, keyed by source span (`check/mod.rs:183-184`). The
runtime looks it up by the trapping instruction's span when no pending-call plan applies
(`vm/exec.rs:1390-1402`). The compiler hands the validator and the ownership pass only the
per-body union of those slots (`vm/compile.rs:129-157`, `vm/verify.rs:43`), so exactness at
a trap site is unobservable to both, and two instructions sharing a span share a plan.

Two declarations are also missing from `Body` (`vm/code.rs:308-341`). **Parameters have
no mode**: `params` is a count (`vm/code.rs:315`), and `inout` exists only as call-site
writeback entries, from which the validator derives which parameters a callee must keep
initialized. **Closures have no declared capture arity.** A closure call and a spawn resolve
their body through `closure_bodies[(module, ClosureId)]` (`vm/exec.rs:3631-3633`,
`3977-3978`), a site that "survives a REPL recompilation even when this program's dense body
IDs move" (`vm/code.rs:311-314`). A REPL entry compiles a new program and resumes the
retained state, closure values included, against it (`repl.rs:516-520`). Nothing states that
the body found at a retained closure's site expects the captures that closure carries, and a
missing site is a Rust index panic rather than a refusal.

The [oracle record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md) already lists these as
outside the admitted validator properties: "Dynamic capture contents and arity, field or
element initialization, borrowed-owner validity, owner disposition, scope balance, cleanup
completeness ... remain outside it" (line 258). Place holes and capture-window containment
are decidable from today's bytecode and are being added separately. The properties above are
not, and no amount of validator work makes them so: the information is absent.

## Program

Three accepted programs show the forks.

1. [`generic_functions_run_type_erased-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/run/generic_functions_run_type_erased-01.wzi)
   and its checked twin
   [`generics_infer-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/check/generics_infer-01.wzi)
   define:

   ```wzi
   fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {
       Pair(first: p.second, second: p.first)
   }
   ```

   `A` and `B` carry no `Copy` bound, so under ADR-0082 both field reads are partial moves
   out of `p`. Today they lower to this shape (schematic; register numbers and argument
   seating omitted):

   ```text
   Load        t1 <- p
   TakeProject t2 <- t1.1
   Load        t3 <- p
   TakeProject t4 <- t3.0
   Call        r  <- Pair(t2, t4)
   ```

   The same five instructions result from `fn firsts(p: Pair<Int, Int>)` reading
   `Pair(first: p.second, second: p.first)`, where both reads copy. Under this record the
   first program lowers to:

   ```text
   Load        t2 <- move p.1
   Load        t4 <- move p.0
   Call        r  <- Pair(t2, t4)
   ```

   and the `Int` version to `copy p.1` and `copy p.0`. A reader, and a validator, see the
   difference in the instruction.

2. [`examples/v0.2/resources.wzi`](../../examples/v0.2/resources.wzi): `close` destructures a
   `Ledger` resource with `match l { Ledger(name: name, entries: entries) => ... }`, which
   spec chapter 12 defines as taking the whole resource and then transferring its fields;
   `combine` opens two ledgers with a failing `try` between them, so the trap-site plan at the
   second `open` must name exactly `a` and nothing else.

3. `renaming_an_item_does_not_rekey_a_closure_it_created` (`crates/wizc/src/repl.rs:2084-2091`)
   stores a closure, redefines the item that created it, and calls the stored closure from a
   later entry's program. That later program is the one whose body the closure resolves to.

## Decision

**Every WIR-M operand that can transfer ownership names its place and one mode, `copy`,
`move` or `borrow`; lowering emits `move` exactly where the checker ends a place's
ownership, and the ownership pass may only strengthen `copy` into `move` or `borrow` and
insert releases. `Body` declares its parameter modes and captures, every instruction names
its abnormal-exit plan in `Program`, and the validator decides disposition and cleanup
exactness from the bytecode alone.** The portable image format does not change.

### 1. One operand mode

A **place** is a root, `Local(register)` or `Capture(index)`, and a path in the program path
table, where entry zero is the empty path. A **value operand** is a place and a mode:

| Mode | Meaning | The place afterwards |
| --- | --- | --- |
| `copy` | Produces a new owner of an equal value | Still owned. Refused when the value's ownership class is `linear` |
| `move` | Transfers the value | Moved out: it may not be read, copied, borrowed, moved or disposed until an instruction writes it again |
| `borrow` | Reads without transfer | Still owned; valid only under the existing borrowed-owner rules (`vm/verify/borrows.rs`) |

A `move` of a place with a non-empty path is a **partial move**: exactly that path becomes
moved out, and the root stays owned with that hole. An instruction never disposes a value it
does not name as an operand, with one exception: frame retirement, at `Return` and on an
abnormal exit, retires the `counted` owners the frame still holds, as it does today. A
`linear` owner is never retired implicitly.

The mode replaces the opcode twins that encode it today. Each pair becomes one instruction
whose value operand carries the mode: `Dup`/`Move`, `Load`/`Borrow`/`TakeLoad`,
`Store`/`TakeStore`, `WritePath`/`TakeWritePath`, `Project`/`TakeProject`,
`ReadPath`/`TakeReadPath`, `Some`/`TakeSome`, and `IterElem`/`IterTake`. `CaptureSrc`
keeps its storage distinction (shared cell, boxed cell, snapshot) and takes the same mode for
snapshots, so `LocalCopy`/`LocalMove` and `CaptureCopy`/`CaptureMove` become one snapshot
source with a mode. An extracting instruction never consumes its base: consuming a part is a
partial move of that part, and the residue of the base is disposed by its own `Release`,
cleanup entry or frame retirement. `TakeProject`'s "consume the aggregate, keep one field"
is therefore `Load dst <- move t.f` followed by whatever disposes `t`.

Operand and constructor windows (`Call`, `List`, `Tuple`, `MapLit`) always transfer their
registers and carry no per-slot mode; seating into the window is where a `copy` or `move`
is chosen. Instructions whose operands are only read and never transferred by definition
(arithmetic, comparison, branch conditions, `IsVariant`, `Concat`, `Format`, `IterLen`)
carry no mode.

### 2. Lowering emits source moves; the optimizer strengthens copies

Lowering emits `move` exactly where the checker's ownership judgment ends a place's
ownership: a by-value use of a value whose type lacks `Copy` (the checker's `linear_exprs`,
generic parameters without a `Copy` bound included), binding such a component in a pattern,
taking the iterable of a consuming `for`, and returning a value. Everything else is `copy` or
`borrow`.

The ownership pass keeps its liveness analysis and its eligibility guards, which become
conditions on two rewrites: `copy` to `move` when the source is dead on every normal path
and the instruction's abnormal-exit plan does not name it, and `copy` to `borrow` under the
existing borrow rules. It inserts `Release` of owners the validator's state holds. It never
weakens, removes or relocates a `move`. The pass contract is therefore a relation the
validator can check across the pass: at every instruction, the modes after the pass are
equal to or stronger than the modes before it.

### 3. Partial moves, destructuring and consuming iteration

Field, tuple-element and payload moves are partial moves on constant field paths, tracked as
a tree of move paths per root. Collection elements reached through a dynamic index or key are
summarized as one element path `[*]` per collection place. A move through `[*]` leaves a hole
value that structural cleanup already skips (`interp/value.rs:538-550`), so a plan names the
collection with no moved path; a read through any element of a collection whose `[*]` is
moved is refused unless that instruction is the refill (an `inout` writeback, a
`TupleWrite` target, or the iteration cursor's own take).

**Destructuring.** The test phase of a refutable pattern reads with `borrow`. Once an arm
is selected, its binding phase emits `move` for each non-`Copy` component and `copy` for each
`Copy` component. A consuming pattern of a declared resource first moves the whole resource
into the scrutinee temporary and then moves its fields out, as spec chapter 12 states.

**Consuming iteration.** The loop head emits `move` of the iterable place into a cursor
register, which is where the checker already considers the iterable consumed. Each turn
moves one element out of the cursor through `[*]` into the binder. Every exit of the loop
(exhaustion, `break`, `return`, trap, cancellation) disposes the cursor through a cleanup-plan
entry that names it, so remaining elements close and taken ones are skipped as holes.

### 4. Ownership class is a pointwise fact

`resource_masks` and `resource_states` are removed. An instruction-aligned
`result_ownership` vector records each instruction result's class: `none`, `counted` or
`linear`, where `linear` means a value that may contain a linear component under ADR-0082.
It is kept aligned through every rewrite exactly as `scalar_results` is under ADR-0107, and a
result with a scalar representation fact must be `none`. Parameters and captures declare
their class on `Body`. The validator propagates class through moves and refuses a `copy` of a
`linear` value.

### 5. Parameter modes and declared captures

`Body.params` becomes a list of parameter declarations, each `by-value` or `inout` with its
ownership class. `Body` gains a capture list, each entry declaring cell or snapshot storage
and its class; its length is the body's capture arity. The validator requires:

- every `Closure` instruction's capture list to have the target body's arity, with shared and
  boxed sources matching cell captures and snapshot sources matching snapshot captures;
- every `Capture(index)` root in a body to be below its declared arity;
- every direct named call's writeback set to equal the callee's `inout` parameter set, a
  builtin call's to match its signature's `first_inout` (`check/world.rs:631-636`), and an
  indirect, struct or variant call to use the empty writeback entry, because a function with
  an `inout` parameter is not a value (spec chapter 5);
- every `inout` parameter to be owned, not moved out, at every return.

### 6. A REPL entry is checked against the program it replaces

Before a REPL entry's program executes, the machine checks it against the last published
program: every closure site registered there is registered in the new program with an
identical declaration (parameter modes and classes, capture arity, storage and classes). A
mismatch refuses the entry with the existing rejection before any instruction runs, and the
session stays as it was. By induction over published entries, every retained closure value
resolves to a body whose declaration matches the captures it carries, the site lookup is
total, and no retained value has to be walked.

### 7. Every instruction names its abnormal-exit plan

`Body.pending_call_drops` and the runtime's span-keyed lookup of the checker's
`unwind_drops` are replaced by one instruction-aligned `Body.unwind` vector. Each entry names
an interned plan in `Program.cleanups`, entry zero being the empty plan, and each plan
declares its kind: a scope plan runs as listed; a pending-call plan runs after the argument
owners the call has already taken, as `vm/exec.rs:1375-1389` does today. The `unwinding`
parameter of the validator and of the ownership pass is removed. Ordinary structural
`Cleanup` instructions keep their plans.

### 8. What the validator decides

The validator adds one forward move-path dataflow per body, before and after the ownership
pass, beside the existing initialization and borrow analyses. At a join a place is owned only
if it is owned on every incoming path. It refuses, with the existing bytecode-invariant error
and body and instruction position:

- a read, `copy`, `borrow`, `move` or disposal of a moved-out place;
- a `copy` of a `linear` value;
- a `linear` owner that reaches `Return` still owned, or is disposed twice;
- a join at which a `linear` place is owned on one incoming path and moved on another;
- an instruction whose abnormal-exit plan omits a live `linear` owner of the frame, names one
  that is moved out or not live, or states moved paths different from the dataflow state;
- a structural `Cleanup` whose plan differs in the same way from the owners leaving scope;
- a violation of the declarations in section 5.

Cleanup **order** stays the checker's reverse-lexical order and remains covered by the
ordered cleanup-trace tests; this dataflow checks sets and moved paths, not order.

## Rejected

- **Per-instruction owner-set annotations checked by the verifier**, after the JVM
  `StackMapTable` of JSR 202. JSR 202 added stack maps because the classic verifier's
  "complex iterative dataflow algorithm" was "expensive in both time and space and is also
  difficult to fully specify"; frames let the runtime verify in one pass. Wizzy's problem is
  not verification cost, since the validator already runs worklist dataflow
  (`vm/verify/initialization.rs:564-656`); it is missing information. Frames only at block
  entries leave moves inside a block inferred. Frames at every instruction state the result
  of a move rather than the move, cost a register-by-instruction product of metadata, and
  must be rewritten after every inserted release, the realignment burden that
  `vm/memory.rs:387-454` already carries for five vectors. A dump of owner sets is also far
  harder to read than `move p.1`.
- **Linear resource typing of WIR-M registers**, in the style of typed assembly language and
  its linear descendants. It would need a type for every register in a VM whose generics
  execute type-erased ([compiler architecture](../design/compiler-architecture.md), line 91),
  and would re-derive ADR-0082's structural linearity in a second type checker inside the
  trusted path. The part a verifier needs, refusing to copy a linear value and requiring it to
  be consumed, is kept as validator rules over section 4's class fact.
- **Infer moves in the validator from cleanup plans.** This is the status quo that stopped
  twice. The validator would learn the moves from the plans whose exactness it exists to
  check, which is circular.
- **More opcode twins**, a `Take` form for every partial move and capture. The tree already
  has eight twin pairs and paired capture sources, and `LocalMove` and `CaptureMove` are
  executed (`vm/exec.rs:2970`, `2983-2990`) and matched by the native tier (`native.rs:4609`)
  but emitted by no production path (`vm/compile/expr.rs:176-207`). Two spellings of one
  concept is the construct "one mechanism per job" forbids.
- **A precomputed move-path side table beside unchanged instructions.** It has the owner-set
  problem: a second record, produced by the same compiler, that every rewrite must keep
  aligned, and the instruction still does not say what it does.
- **A per-call dynamic check of closure arity.** It runs after earlier effects, which
  ADR-0115 already refused as a validation strategy, and it checks each call instead of the
  one place where the mismatch can arise.

## Interactions

- **Memory:** the ownership pass contract narrows to `copy`-to-`move`, `copy`-to-`borrow`
  and release insertion. Reference-counting decisions stay in WIR-M (ADR-0086). Source moves
  lowered as `move` can only remove retains relative to today's duplicate-then-transfer shape.
  The [pass-contract rows](../design/compiler-architecture.md#pass-contracts) for "Checked
  program to WIR-M bytecode" and "Ownership optimization (WIR-M)" (lines 355-356) and the
  [memory checkpoint](../design/memory.md#implementation-checkpoint) sentence at line 139 are
  rewritten in the implementing change.
- **Effects:** none.
- **Authority:** none.
- **Concurrency:** a spawned thunk and a resource moving between tasks under
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) are ordinary `move`
  operands. A parked instruction rewinds by one and keeps its plan, because plans are per
  instruction. ADR-0137's refused-call argument owners remain a pending-call plan.
- **Tooling:** bytecode dumps show modes and places. `wzi explain-memory` and the other tools
  that read WIR-H are unaffected.
- **Native and component boundaries:** the native tier consumes every twin opcode, the
  capture sources and the resource masks (`native.rs`, `native/preparation.rs`), and must
  migrate to modes and class facts while keeping every ADR-0107 fixture. Native parameter
  publication must accept a by-value parameter that was moved out. The portable image and
  component boundaries are unchanged (see Migration status). `native.rs` is in the
  runtime-tcb lane and the producer paths in `vm/` and `artifact.rs` are in no lane
  ([lanes](../lanes.md), lines 41 and 44), so the implementing task needs the owner's grants
  under [ADR-0144](0144-concurrent-work-is-partitioned-by-lane.md).
- **Self-hosting:** [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)
  puts the compiler inside the closure. A WIR-M whose ownership is checkable without trusting
  its producer lets the same validator check the self-hosted compiler's output.
- **Theory track:** none. Structural validation establishes a consistent representation, not
  semantic preservation, and moves no theorem out of `specified`.

## Migration status

This lands in greenfield incubation. ADR-0126 excludes "implementation details, IR shapes,
optimizer strategies" from compatibility promises, no Wizzy program's meaning or spelling
changes, and no pinned project exists, so no migration epoch, targeted error or `wzi migrate`
step is created.

**Portable artifact version.** The portable format does not change. Version 1 admits only
the monomorphic scalar core and refuses aggregates, projection, closures and captures,
resources, iteration and `inout` ([portable bytecode](../design/portable-bytecode.md#version-1-source-boundary)),
and its instruction set already distinguishes copy (opcode 5), move (6) and release (7)
(`crates/wizrt/src/codec.rs:258-259`). Export maps `copy` and `borrow` to opcode 5 and `move`
to opcode 6, as `artifact.rs:344-350` maps today's forms. The header stays `WIZART\0\0`
major 1 minor 0 (`codec.rs:8-10`) and the tokens stay `wizzy.bytecode-v1`,
`wizzy.runtime-v1` and `wizzy.effects-v1`. The first portable image that admits aggregates,
closures, resources or `inout` carries this record's modes, places, body declarations and
plans, and is format major 2 with the token `wizzy.bytecode-v2`, because a version 1 validator
cannot check ownership. A version 1 runtime already refuses it at the header
(`codec.rs:58-60`). A major 2 runtime refuses version 1 images the same way, and no image is
migrated: under greenfield incubation an artifact is rebuilt from source with `wzi build`.
The in-memory `Program` is not a serialized contract (ADR-0114 rejected serializing it); its
cross-entry compatibility is section 6.

Implementation proceeds in dependency order, with the full gates at every step:

1. Program-owned abnormal-exit plans (section 7), behavior-preserving; remove the `unwinding`
   argument.
2. Parameter and capture declarations and the REPL entry check (sections 5 and 6).
3. Collapse the twin opcodes into modes with lowering emitting today's forms, so every
   corpus program's bytecode maps back to the base bytecode exactly.
4. Lower source moves (sections 2 and 3) and replace resource masks with class facts
   (section 4), migrating the VM, the native tier, export and the memory oracle.
5. Add the move-path dataflow to the validator (section 8), then rewrite the pass-contract
   rows, the memory checkpoint and the oracle record.

## Acceptance

- Before and after ownership optimization, the validator refuses each violation listed in
  section 8 and section 5, and admits every program in `examples/` and the classified
  fixture corpus. Each refusal has a fixture pairing valid bytecode with the violation across
  joins, backward edges, partial moves, destructuring, consuming iteration, calls, captures,
  cells and cleanup; existing initialization and borrow fixtures keep their assertions and
  refusal positions.
- The two payload properties are decided from bytecode: in the `swap_pair` fixtures both field
  reads are `move` operands on paths of `p` and the scope plan's moved paths equal the
  dataflow state; in a `Copy` counterpart they are `copy`. A body whose closure capture list
  disagrees with its target's declared arity is refused.
- Negative controls, each applied only in an isolated checkout, are caught by unchanged
  fixtures or corpus programs: lowering one destructuring `move` of a resource as `copy`;
  deleting one inserted `Release` or weakening one `move` in the ownership pass; dropping `a`
  from the trap-site plan at the second `open` in `combine` in `examples/v0.2/resources.wzi`.
  No production pass is weakened to show any of them.
- The REPL entry check has a success test (an entry that keeps every retained site's
  declaration) and abnormal-exit tests: a constructed next program that changes one retained
  site's capture arity is refused before any instruction runs with the session unchanged, and
  the check under an exhausted or cancelled compiler budget publishes nothing.
- Representation round-trip: at migration step 3, mapping every corpus body's new operands
  back to the removed twin opcodes reproduces the base bytecode exactly. After step 4, every
  portable artifact fixture encodes to the same bytes as at the base, and decoding and
  re-encoding each is the identity.
- Costs are measured on the corpus at the base and after, and recorded in the
  [oracle record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md): total instructions and
  interned plan entries (bytecode size); lowering plus ownership-pass time under the declared
  compiler profile (compile time); validator time and peak dataflow state (validation time);
  and VM instructions executed on the retained memory gate. No program in the retained memory
  gate increases its retain, copy-on-write clone or allocation count, and native and VM
  execution still agree as ADR-0086 requires.
- `cargo fmt --all`, strict all-target Clippy with and without `stack-profile`, the complete
  test suite, the documentation tests, the site check and the generated agent-reference check
  are clean.

## Rationale

Explicit operand modes put the fact where the checker needs it, in the instruction, so the
validator decides disposition from the bytecode and checks the producer's plans against it
instead of learning moves from those plans. Owner-set frames state the same fact as a
consequence, so every rewrite must recompute them, and linear register typing states more
than a validator needs at the cost of a second type checker. With modes, the optimizer's
burden is one monotone rewrite, and a dump reads as what it does.

The precedents point here (`cited`). Rust's MIR distinguishes `Operand::Copy` from
`Operand::Move` ([`rustc_middle::mir::Operand`](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_middle/mir/enum.Operand.html)),
indexes places into a tree of move paths ([rustc-dev-guide, Move paths](https://rustc-dev-guide.rust-lang.org/borrow-check/moves-and-initialization/move-paths.html)),
and checks them with the `MaybeInitializedPlaces` and `MaybeUninitializedPlaces` dataflow
analyses. Its documentation also marks the operational meaning of `Move` as needing
clarification; this record avoids that question by making "moved out" a validation fact, not a
runtime erasure. Swift's Ownership SSA gives each owned value a lifetime "consumed exactly once
along all paths through a function" and verifies it
([swift/docs/SIL/Ownership.md](https://github.com/swiftlang/swift/blob/main/docs/SIL/Ownership.md)),
though over SSA values rather than places. Perceus (Reinking, Xie, Leijen and Swierstra,
PLDI 2021) inserts explicit reference-counting instructions from a core language with
explicit control flow and formalizes them in a linear resource calculus, the lineage of
WIR-M's ownership pass. Ullrich and de Moura's "Counting Immutable Beans" (IFL 2019) gives
parameters owned and borrowed annotations, the precedent for declaring parameter modes on a
body. The rejected alternatives are also cited: JSR 202, Java Class File Specification Update
(final release 2006), introduced split verification with stack maps, specified in JVMS §4.7.4
and §4.10.1, and Leroy's "Java Bytecode Verification: Algorithms and Formalizations" (Journal
of Automated Reasoning 30, 2003) recasts bytecode verifiers as dataflow analysis. The typed
low-level line is Morrisett, Walker, Crary and Glew, "From System F to Typed Assembly
Language" (TOPLAS 21(3), 1999); Smith, Walker and Morrisett, "Alias Types" (ESOP 2000); and
Ahmed, Fluet and Morrisett, "L3: A Linear Language with Locations" (Fundamenta Informaticae
77(4), 2007). Move's "Resources: A Safe Language Abstraction for Money" (Blackshear and
others, arXiv 2004.05106, 2020) proves resource safety for an executable bytecode language,
which shows the property is checkable at bytecode level when the bytecode carries it.

Costs are recorded here rather than argued away.

1. **Bytecode grows.** An extracting instruction no longer consumes its base, so some
   `TakeProject` and `TakeReadPath` sites become a partial move plus a separate disposal, and
   per-instruction exact plans intern more distinct plans than span-keyed ones. In the VM each
   extra instruction is one more dispatch.
2. **Every consumer migrates.** The twin opcodes are matched in the VM, the ownership pass
   and its oracle, export, the validator, and most heavily the native tier. The native
   migration is the riskiest step and must keep every ADR-0107 fixture.
3. **Lowering takes on the checker's move facts.** A disagreement between the checker and
   lowering now surfaces as a validation refusal of an accepted program: an internal error
   rather than silently different reference counting. That is the purpose, but it adds a new
   class of failure to diagnose.
4. **Independence stops at the class fact.** The validator decides disposition and cleanup
   exactness without trusting the producer, but whether a result is `linear` remains the
   producer's claim, checked only for consistency with scalar facts and through moves. A
   producer that marks a linear value `counted` escapes the copy check.

## Revisit if

- The move-path dataflow cannot run within the declared compiler profile on the accepted
  corpus, or its measured validation state exceeds the corpus's current initialization state
  by more than the tracked move paths explain.
- The partial-move and disposal split produces a measured regression on a retained native
  performance gate row that native lowering cannot remove.
- WIR-M adopts SSA values across the whole boundary, which ADR-0107 names as its own revisit
  trigger; ownership would then belong on values, as in Ownership SSA, rather than on places.
- A portable major 2 design shows that this record's place and plan encoding cannot be
  validated within ADR-0115's budgets.

**Amended 2026-12-22 by this note.** Section 6 compared closure sites only. A session renames what
its own declarations held, so a later entry can still change what the session's source means in one
way: by taking a name the prelude held. After `let n = sum([1, 2])` and a `fn sum` that returns a
`String`, stage 0 read the kept `Int` as a `String` and crashed, and a kept function value that
called `sum` answered from the new function. A kept value also holds ids, and a later entry could give an id to something
else: after `let say = print`, an entry that used `abs` made `say` another builtin, and a new `enum`
made a kept `json.Value` that enum. Two changes.

- The first sentence of section 6 reads: before a REPL entry's program executes, the machine checks
  it against the last published program, in this order.
  1. Every session local the last program had is still there with the same type, a declared type's
     fields, variants and `close` included. Otherwise the entry is refused with "a retained local's
     type changed".
  2. Every closure site registered there is registered in the new program with an identical
     declaration: parameter modes and classes, parameter and result types, and capture arity,
     storage, classes and types.
  3. Every function value the session's code builds, a closure or a named function wherever it is
     kept, names the same functions, builtins and constructors in the same order, and so does every
     session function, method, `close`, constant and default it reaches. A failure of 2 or 3 is "a
     retained closure's declaration changed".
  4. When a registered closure captures a dictionary, every conformance the last program had is
     still at its index with the same interface, type and witnesses. Otherwise the refusal is that
     of 2 and 3.

  A function is the same when its module, item and instance are, since a program numbers only the
  functions it reaches. A session is lowered erased by both compilers, so a session has one
  instance of each function. The new program's launch is decided before this check. A declaration
  no function value reaches may still come to call the new function, as it would in a file.

  The check refuses more than it must, since it walks no value and follows no dictionary. A value
  the session no longer keeps counts. An interface call counts as a call of every implementation it
  can reach. The codecs a session derives for its types come after its written items and
  conformances, so a new `conform` is refused while a closure that captured a dictionary is
  registered and the session has such codecs, and a new item is refused while a session function
  that a function value reaches calls such a codec through its interface.
- An id a kept value holds means the same in every later program. A session's types, interfaces and
  conformances are numbered in the order its entries brought them in, the prelude's first and a
  standard module's where the session imports it, so a new entry adds ids after the ones in use.
  A builtin kept as a value is named by its place in the language's table, not in its program's.
- Both compilers' sessions run the one check, `verify_successor` in `crates/wizir/src/session.rs`.
  The Wizzy compiler wrote the session's `main` as a numbered item, so each declaration after a
  closure changed that closure's site and was refused; it writes the `main` marker now.
- The Acceptance gains the REPL sessions "the session refuses a declaration that changes a retained
  value", "the session accepts a declaration no retained closure calls", "the session keeps function
  values as later entries use them at other types" and "the session keeps what it named when an entry
  adds a type, an import or a conformance" in `compiler/frontends.json`, and
  `a_retained_local_keeps_its_type` and `a_retained_value_names_what_it_did` in
  `crates/wzi/tests/cli.rs`.

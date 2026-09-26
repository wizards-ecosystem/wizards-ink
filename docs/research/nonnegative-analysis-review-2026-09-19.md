# Nonnegative analysis review and reply draft

- Date: 2026-09-19; implementation record added 2026-09-22 and revised after review on 2026-09-23
- Lifecycle: implementation record
- Status: the review's proposed direction is implemented; the correspondence draft is retained as written

This note records what the proposed reply to Dominic Kennedy means, which conclusions are
supported by Wizzy's current semantics and implementation, and which question remains open.
The short answer is that Dominic's overflow example does not wrap in Wizzy, but it still
exposes the need to state arithmetic and trap behavior inside the analysis. It does not
resolve whether the loop handling it reviewed is sound. The [implementation
record](#implementation-record-2026-09-22) at the end says what replaced that loop
handling on 2026-09-22; the sections before it describe the code as reviewed on
2026-09-19.

## What to understand before sending the reply

Four points carry the whole exchange:

1. Dominic's counterexample is valid for wrapping arithmetic and exposes an assumption that
   every sound analysis must state.
2. Wizzy does not wrap on ordinary integer overflow, so that exact execution traps before
   the optimized remainder. Explaining this supplies the missing semantic fact; it does not
   dismiss the counterexample.
3. The trap behavior supports the local rule for addition, but the loop traversal remains a
   separate soundness problem. The reply does not claim that the existing analysis is sound.
4. The proposed change is to make the loop argument explicit through a fixed-point
   control-flow analysis. The question to Dominic asks how much of that system should be
   formally verified first.

## Why the discussion started

Wizzy's native backend asks whether an integer register is nonnegative at a particular
instruction. A successful query lets lowering simplify division and remainder by powers of
two. For example, when `x >= 0`, `x % 8` can be lowered as `x & 7`. That replacement is not
valid for every negative value: `-1 % 8` is `-1`, while `-1 & 7` is `7`.

The current query works backward through every assignment that can reach the instruction.
When it encounters the same active `(instruction, register)` question through a loop, it
stops expanding that path and continues checking the other assignments. The original
question to Dominic was whether this closes a loop soundly or lets a cyclic proof assume its
own conclusion. The exact example and source excerpts sent with that question are in the
[original review attachment](artifacts/nonnegative-analysis-2026-09-19/loop-review.md).

Dominic answered that the analysis might be unsound even without a loop if integer addition
wraps. His example adds `7` to `Int.MAX`, obtains a negative wrapped result, and then shows
that replacing signed remainder with a mask changes the answer. He explicitly made the
answer conditional on Wizzy's integer semantics. He then suggested treating the code as an
abstract interpretation and recommended two papers about that framework and the verification
of its instruction rules.

## What the overflow example establishes

The exact execution in Dominic's example cannot reach the remainder instruction in Wizzy.
[ADR-0013](../decisions/0013-numeric-semantics.md) defines `Int` as a signed 64-bit integer
whose overflow traps in every build mode. Native `AddInt` uses `sadd_overflow`, branches to a
trap on overflow, and writes the destination register only on the normal path. The remainder
optimization does not remove that earlier overflow check.

For `Int.MAX + 7`, Wizzy therefore traps at the addition. It does not place a wrapped
negative value in the destination register. If two nonnegative inputs reach the normal
successor of `AddInt`, their mathematical sum fits in `Int` and is nonnegative. This supports
the local rule used for a normally completed addition.

This is not a proof of the complete analysis. The overflow example checks one instruction
rule. The original concern is about how facts from many rules are combined across entry
paths, branches, register reuse, calls, and loops. A sound local rule can still be used by an
unsound traversal.

The example also improves the specification of the analysis. Its property should be stated
as:

> If `nonnegative_at(body, pc, reg)` returns `true`, every execution that reaches `pc`
> normally has a nonnegative integer in `reg`.

"Normally" means that the execution has not already trapped. Trap behavior is part of the
instruction semantics used to justify the fact, not a side assumption.

## Abstract interpretation in plain language

Abstract interpretation replaces exact runtime values with a small set of facts that are
cheap for the compiler to compute.

For this analysis, the first useful abstract values are:

- `Nonnegative`: every represented integer is at least zero.
- `Unknown`, often written as `top`: the represented integer may have any `Int` value.

`Unknown` does not mean that the program value is missing. It means the analysis cannot prove
the narrower fact. An unreachable program point can be represented separately, such as by no
incoming state, rather than being confused with `Unknown`.

An abstract transformer is the rule for one instruction. Examples include:

- `Int(dst, 4)` gives `dst` the fact `Nonnegative`.
- `Int(dst, -1)` gives `dst` the fact `Unknown` in this two-fact domain.
- A normally completed `AddInt(dst, a, b)` gives `dst` the fact `Nonnegative` when both
  inputs are `Nonnegative`; otherwise it gives `Unknown`.
- An operation the analysis does not understand gives its destination `Unknown`.

At a branch join, a register remains `Nonnegative` only if it is nonnegative on every
reachable incoming path. One `Unknown` path makes the joined fact `Unknown`.

A fixed-point computation repeatedly carries these facts through the control-flow graph
until another pass would change nothing. For a loop initialized with `x = 0`, the entry edge
first establishes `Nonnegative`. If the loop update preserves that fact on normal completion,
the backedge carries `Nonnegative` to the header too. The result comes from the entry fact and
the update rule together. It does not come from declaring a repeated question true.

The [Cousot and Cousot 1977 paper](https://www.di.ens.fr/~cousot/COUSOTpapers/publications.www/CousotCousot-POPL-77-ACM-p238--252-1977.pdf)
provides the general fixed-point and lattice framework behind this explanation. It covers much
more than this two-fact analysis. The relevant lesson here is that the instruction rules, the
way incoming facts are combined, and the chosen fixed point all belong to the soundness
argument.

## What the verification paper contributes

[First-Class Verification Dialects for MLIR](https://dl.acm.org/doi/10.1145/3729309)
separates concrete instruction behavior from the abstract rule intended to describe it. It
can lower those descriptions both to executable code and to solver formulas. The solver can
then check that every concrete output represented by an abstract input is included in the
abstract output.

Applied to Wizzy, the concrete behavior of `AddInt` includes two outcomes:

- Overflow traps and has no normal destination value.
- Non-overflowing addition continues with the mathematical sum stored in the destination.

The abstract rule only needs to describe values on the normal successor, but that boundary
must be explicit in the concrete semantics used for verification.

The paper mainly helps with local instruction rules expressed over SSA values. SSA, or
static single assignment, gives every computed value its own name. It does not by itself
verify the code that moves facts through a whole control-flow graph.

## Why the reply no longer asks about converting Wizzy to SSA

That question is already answered by Wizzy's architecture. WIR-M reuses register numbers,
but [ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)
requires native proofs to belong to exact instruction results. Producer tracing must use a
unique reaching assignment rather than a register-wide fact. The ADR says that adopting SSA
through the whole WIR-M boundary would be a reason to revisit the design, not the current
plan.

The native backend also already contains forward worklist analyses over register state. A
new SSA conversion is therefore neither the immediate uncertainty nor the smallest next
step for this analysis.

## The remaining risks in the current query

The loop rule remains the main unresolved soundness question. In
[`nonnegative_at`](../../crates/wizc/src/native/preparation.rs), encountering an active
query skips that dependency. This resembles an inductive assumption, but the code does not
separately establish the base case and preservation step as an explicit fixed-point solver
would.

Call writebacks are a second gap. An `Op::Call` has one ordinary destination and may also
write values back into caller locals used for `inout` arguments. `reaching_assignments`
currently relies on `Op::assigned_reg()`, which reports the ordinary destination but not all
writeback roots. Other native dataflow code handles those roots explicitly. The sign proof
cannot be treated as complete until writebacks are either modeled or proven unable to affect
the queried register.

`IncrementInt` requires a separate justification. Its specialized native lowering relies on
the range-loop guard to rule out overflow. Nonnegativity alone is not enough to justify an
unchecked increment. Any transformer for it must include the guard invariant it depends on
or conservatively return `Unknown`.

## Proposed implementation direction

The working direction, not yet an accepted design change, is:

1. Replace active-query cycle closing with a control-flow computation that runs until its
   facts stop changing.
2. Keep facts tied to a program point and register, consistent with ADR-0107.
3. Define the concrete normal and trapping behavior of each supported instruction.
4. Define a small abstract rule for each instruction and use `Unknown` for unsupported cases.
5. Join every reachable predecessor and account for every write, including call writebacks.
6. Test the analysis against a small independent concrete model before allowing more native
   optimizations to depend on it.

This direction uses the repository's existing control-flow analysis style. It does not yet
decide how much of the implementation should be formally verified.

## The question for Dominic

The question left in the draft concerns the verification boundary, which is not answered by
the current code or ADRs.

Verifying the instruction rules first would leave the control-flow solver trusted. In this
context, trusted means that the solver is reviewed and tested but is not proved by the same
mechanized check. This is a smaller first project, but the current concern is specifically in
the code that combines facts around a loop.

Verifying the complete analysis end to end would instead establish the property that every
successful query implies a nonnegative runtime value on every normal execution reaching the
query point. That would cover the solver, branches, loops, and register reuse, but it requires
a formal model of more of WIR-M.

The question is useful because Dominic has worked on verifying abstract transformers and on
using them inside a production compiler analysis. It asks where he would draw that boundary
for this specific small, non-SSA compiler. It is a request for engineering judgment, not a
fact that a general search result can settle.

His answer would affect the next verification step:

- A local-first answer suggests verifying the instruction rules, then supporting the solver
  with an independent oracle and adversarial control-flow tests.
- An end-to-end answer suggests formalizing the WIR-M control-flow and trap semantics before
  investing in isolated transformer proofs.

## Reply framing decisions

The draft follows these communication choices from the review:

- Thank Dominic for finding the missing semantic boundary before explaining Wizzy's trap
  behavior.
- Present the trap interpretation tentatively with "I believe" and invite correction. Do
  not frame it as "that is not what I meant."
- Say that the papers are being worked through and state only the takeaways used here. Do not
  imply complete mastery of either paper.
- Respond to the concern with a concrete change in approach. Do not defend the existing
  active-query cycle rule.
- Ask one experience-based question about the verification boundary. This fits Dominic's
  work on abstract transformers and cannot be answered merely by restating a definition.
- Do not ask whether Wizzy should adopt SSA. ADR-0107 and the existing backend already answer
  that question for the current architecture.

## Unsent reply draft

> Hi Dominic,
>
> Thanks, this helped me see the issue more clearly. Your example made me realize that
> overflow behavior needs to be part of the analysis itself.
>
> In Wizzy, `AddInt` traps on overflow before writing its result, and the remainder
> optimization does not remove that check. So I believe `Int.MAX + 7` would stop at
> instruction 2 instead of producing a negative value in `r3`. Please let me know if I am
> missing something there.
>
> I've started working through both papers. My main takeaway from the Cousot paper so far is
> that the facts should flow through the program until they settle. That gives me a much
> better basis for handling loops than stopping when I encounter a question I am already
> checking.
>
> The verification paper also helped me see that I should separate what an instruction
> actually does from the rule the analysis uses for it. That would let me check each rule
> against Wizzy's real behavior, including traps.
>
> My next step is to replace the current backward traversal with a control-flow analysis
> that computes the facts until they stop changing. Wizzy already uses that general structure
> for some other compiler facts, so I can build on it. I also need to make sure the analysis
> sees every way a register can change, including call writebacks.
>
> One part I am still unsure about is what I should try to verify first. The second paper
> gives a path for checking each instruction's rule, but the part I trust least in my current
> analysis is how it carries and combines facts around branches and loops. For a small
> analysis like this, would you start by verifying the instruction rules and treating the
> control-flow machinery as trusted, or would you try to check the complete analysis end to
> end?
>
> I'd value your sense of where that boundary works best in practice.
>
> Thanks again,  
> Isaac

## Claims made by the draft

Before sending, Isaac should be comfortable defending these statements:

1. Wizzy traps on ordinary integer overflow in every build mode.
2. Native `AddInt` checks overflow before it writes the destination.
3. The remainder optimization does not remove the earlier addition or its trap.
4. The current active-query rule is not a sufficient explanation of loop soundness.
5. Existing Wizzy analyses provide a forward control-flow worklist pattern to build on.
6. Call writebacks are not all represented by `Op::assigned_reg()`.
7. The papers motivate separate concrete semantics, abstract instruction rules, and a
   fixed-point computation, but reading them does not itself prove Wizzy's analysis.
8. The proposed question asks about the scope of verification, not whether Wizzy should
   adopt SSA.

The first three claims are current implemented behavior. Claims four and six identify why
the existing proof is incomplete, not a demonstrated miscompilation. Claim five is an
implementation direction available in the current backend. Claims seven and eight explain
the reasoning behind the reply.

## Implementation record (2026-09-22)

The proposed direction above is implemented. The native tier's sign proof is a forward
fixed point over the body's control-flow graph, computed once per body on one dataflow
engine that the other native register analyses now share, checked against an independent
concrete model, and the native `IncrementInt` lowering traps on overflow unless a range
guard is proven for that step. The evidence class for every claim in this section is
`tested` unless it says otherwise, and the claim names its evidence: a committed test, or a
retained probe. A retained probe ran once as a temporary test module, was never committed,
and is kept with its source, logs and a `MANIFEST.sha256` in the round's task records under
`2026-09-22-round-2/evidence-native-sign/`, outside this repository. The analysis holds for
bytecode the verifier admits; the rules it takes from the verifier are stated below. The
commits, on `lane/native-sign` from `61e2335`:

| Commit | Change |
| --- | --- |
| `d43205a` | `memory_workloads_compile_natively_with_hot_paths` compiles the seven memory workloads natively, asserts `require_native_hot_paths`, and reports `NativeProgram::compile` timings under `--nocapture` |
| `650502a` | `crates/wizc/src/native/dataflow.rs`: `op_successors` moved, `reverse_postorder`, and the generic `forward` fixed point; `preserved_registers` runs on it |
| `208fedf` | `kills`, the one exhaustive kill set, and the direct-parameter analysis on `forward` with its generic arm through `kills` |
| `0cda39c` | `crates/wizc/src/native/sign.rs`: `SignFacts`; every consumer switched; the active-query `nonnegative_at` and `nonnegative_remainder_bound` deleted from `preparation.rs`; the concrete oracle |
| `9d3d8de` | `RangeGuards` and the checked `IncrementInt` lowering |
| `1a5c92b` | `reaching_writes`, `entry_reaches_without_write` and `unique_reaching_assignment` answer from the kill set; `program` threaded to `borrowed_list_origin` |
| `f702f98` | The refused memory gate's `RESULTS.md` entry, this record and the index row |
| `8aa8406` | `scalar_kind_at` back on reaching assignments after the differential corpus showed why (below); one traversal serves both write predicates |
| `1458d1c` | This record's account of why the kind proofs stay on reaching assignments |
| `15f540c` | Widening counts only the rises that arrive over a retreating edge, so a loop-free merge keeps its bound |
| `a141097` | `op_successors` matches every opcode; the engine's helpers are private to their users |
| `f1bab77` | The engine keeps states at block entries; `SignFacts` keeps those entries and each instruction's changes |
| `6e249e2` | This record's corrections after the first review, and the `RESULTS.md` wording |
| `6c91981` | This record's corrections after the second review: the `argued` claims labeled, the retained comparison of the sign answers, the query cost, and the compile timings of the final code |
| the commit that adds this row | The gate record for `6c91981` |

`1a5c92b` and `f702f98` fail `native_regions_agree_on_generated_programs` in
`crates/wizc/tests/differential.rs` with a native crash that `8aa8406` fixes (see [what this
does not settle](#what-this-does-not-settle)); a bisection through this lane should
`git bisect skip` both.

### The engine

`forward(body, entry, transfer, join)` computes the fixed point over the body's blocks. A
block starts at pc 0, at every jump target, and after every instruction that does more than
fall through. The engine keeps one state per block entry that pc 0 can reach and `None` for
every block it cannot; `replay` recomputes the state before each instruction inside a block
by applying the transfers from its entry, so the engine holds one state per block, not one
per instruction. It sweeps the reverse postorder of the reachable graph over a pending set:
every outgoing state of a block is computed before any is joined, so a block that is its
own successor reads its old state. The join is told whether its edge is retreating, meaning
its target does not come after its source in the reverse postorder. Every cycle contains a
retreating edge, so an analysis that widens only there still terminates, while a merge of
forward edges keeps its exact join. That termination on every graph, irreducible ones
included, is `argued`, not `tested`: the tests below bound the sweeps on a few bodies and
the concrete oracle generates only structured flow. The argument is that the retreating
edges are exactly the depth-first back edges and self-loops, so removing them leaves the
reverse postorder topological and every cycle keeps one; a join only raises; a block entry
and register can rise over retreating edges at most four times before it is unknown; and a
new sweep needs a retreating change. The lane's second review checked it and is retained in
the same task records. The sweep count is a `#[cfg(test)]` field that the
tests bound. The tests in `native/dataflow/tests.rs` show the replayed states equal a naive
per-instruction round-robin solver's on branch, loop and nested-loop bodies, that
unreachable code has no state, that a straight body of 1,000 instructions keeps one entry
state, that the reverse postorder visits every reachable instruction once with headers
first, and that a straight body takes one sweep, one loop two, and two nested loops three.
`op_successors`, which every analysis on the engine walks, has no wildcard arm, so a new
opcode must state where control goes before it compiles.

`preserved_registers` and `direct_parameter_analysis::states` are the same functions with
their hand-rolled worklists replaced by `forward`, reading their per-instruction states
back through `replay`. The direct-parameter analysis's generic arm now clears every
register the kill set names instead of only `Op::assigned_reg`. That both still give the
base results rests on a retained probe, not a committed test. It compares each with a
verbatim copy of its `61e2335` implementation over every program it can compile from this
selection: the fixture programs under `crates/wizc/tests/fixtures/embedded/programs` and
`crates/wizc/tests/fixtures/float` (998 of the 1,252 fixture sources; `projects`,
`templates`, `layout-inputs`, `syntax-errors` and `g027` are not read), `examples/v0.1`,
`v0.2`, `v0.3` and `site` (not `future`), the memory workloads in `benchmarks/memory`, and
the `generated/selfhost` rehearsal, 589 programs and 5,055 bodies. It found no
difference in `preserved_registers` on any body, and none in any parameter kind, at
`1458d1c` and again at `f1bab77`. A first comparison on 2026-09-22 reported 221 programs
and 2,582 bodies; it was not retained and its selection is not known.

### The kill set

`kills(op, program)` is one exhaustive `match` with no wildcard arm, so a new opcode fails
to compile rather than silently killing nothing. It names every register whose value the
instruction may change:

- the ordinary destination of every producing instruction, `Store` and `TakeStore` to a
  local, and the register `IncrementInt` steps;
- every `Root::Local` writeback root of a `Call`, whatever the path, because the VM takes
  the place at call time and writes the callee's final value back on return;
- the local root of every place write, whatever the path: `WritePath`, `TakeWritePath`,
  `TupleWrite` and `TakePlace`;
- every consumed source: `Move`, `TakeLoad`, `TakeStore`, `TakeReadPath`, `TakeProject`,
  `TakeSome`, `TakeWritePath`'s value, `TupleWrite`'s tuple, `IterTake`'s collection,
  `Release`, `Return`, `Panic`, the windows of `List`, `Tuple`, `MapLit` and `Call`, and a
  `Closure`'s `LocalMove` captures;
- `Cleanup`'s carried register, which `drive_frame_cleanup` rewrites before each close
  call, and every slot of its plan.

Pure reads kill nothing: `CheckPlace`, the jumps, `Dup`, `Load`, `Borrow`, `Some`,
`Format`, `Project`, `ReadPath`, `ReadPlace`, `IterElem`, `IterLen`, and a `Callee::Value`
register. `kills_cover_every_written_register_of_every_instruction` pins the set per
variant and checks it contains every `assigned_reg`. Some kills are conservative: the VM
only reads `Spawn`'s thunk and `Concat`'s window, and leaves a persistent slot of a REPL
frame in place on `TakeLoad` and `Release`, but the set kills them anyway. A spurious kill
only removes facts, so it is sound for every consumer below.

### The verifier rules the analysis relies on

The analysis describes executions of bytecode the verifier admits, and two of the
verifier's rules carry part of its soundness. The first is that a writeback's parameter
lies inside the argument window: the verifier requires `param < count` for every
writeback of a `Call` ([`vm/verify.rs`](../../crates/wizc/src/vm/verify.rs)). At the call
the VM writes the taken place into the argument register `start + param`, so the kill of
the window covers that register only because of this rule. The second is that a borrow is
invalidated once its lender is written. `Borrow(dst, Root::Local(src))` gives the VM a
reference that later reads resolve through `src`, while the transformer copies `src`'s
bound into `dst`. They agree because the verifier marks a borrow stale when its lender is
written or taken and refuses any read of a stale borrow
([`vm/verify/borrows.rs`](../../crates/wizc/src/vm/verify/borrows.rs),
[`vm/verify/initialization.rs`](../../crates/wizc/src/vm/verify/initialization.rs)), so
every read of `dst` sees the value `src` held at the borrow. Both dependencies are `argued`
from the verifier and VM code cited here, not `tested`: no test runs the analysis on
bytecode that breaks either rule, and the concrete oracle below does not model the
verifier.

### The sign facts

`SignFacts::analyze(body, program)` runs `forward` over one `u64` per register: `UNKNOWN`
(`u64::MAX`), or a bound `h <= i64::MAX` meaning the register holds an `Int` in `0..=h`
whenever the instruction is reached without an earlier trap. The entry state is all
unknown, so a parameter or an uninitialized register proves nothing. The transformers read
their sources from the state before the instruction:

| Instruction | Normal successor | Trap |
| --- | --- | --- |
| `Int(dst, v)`, `v >= 0` | `dst: [0, v]` | none |
| `Dup`, `Load`, `Borrow`, `Store` through a local | copies the source | none |
| `Move`, `TakeLoad`, `TakeStore` through a local | copies the source, then the source is unknown | none |
| `AddInt`, `MulInt`, both sources bounded | `[0, min(ha + hb, MAX)]`, `[0, min(ha * hb, MAX)]` | overflow traps before the write |
| `AddIntImm`, `MulIntImm` with `v >= 0`, bounded source | `[0, min(h + v, MAX)]`, `[0, min(h * v, MAX)]` | overflow traps before the write |
| `SubIntImm` with `v <= 0`, bounded source | `[0, min(h + abs(v), MAX)]` | overflow traps before the write |
| `RemIntImm` with `v > 0`, bounded source | `[0, v - 1]` (not `min(h, v - 1)`, so `x = (x % 8) + 1` loops settle) | none for `v > 0` |
| `IncrementInt` on a bounded register | `[0, min(h + 1, MAX)]` | overflow traps before the write |
| everything else | every register in `kills` becomes unknown | as the instruction defines |

After every instruction every cell register (`body.cells`) becomes unknown, because a
non-escaping closure may write it across any call. A trapping instruction has no normal
successor state to justify, which is the boundary Dominic's example asked for: `Int.MAX +
7` traps at the addition and the remainder's fact describes only executions that reach it.
`Borrow` copies because the native lowering copies a scalar-kinded borrow (`copy_reg`),
which is the code the fact serves; that the VM's reference agrees with that copy is
`argued` from the verifier's borrow rule above.

The join keeps a fact only when every reachable predecessor establishes it: an unknown on
either side is unknown, otherwise the larger bound. A counter per block entry and register
of the rises that arrive over a retreating edge widens to `i64::MAX` after three, so
`x = x + 1` keeps nonnegativity and loses only the bound. Rises over forward edges are not
counted, so a loop-free merge keeps its largest bound: four arms setting a register to 1,
2, 3 and 4 give 4 (`a_loop_free_merge_keeps_its_largest_bound`), where counting every rise,
as the first version of this change did, widened that merge to `i64::MAX`.
`nonnegative_at(pc, reg)` is true for any bound; `upper_bound_at` answers `None` at
`i64::MAX`, so the unchecked native list index, the `AddIntImm` and `MulIntImm`
overflow-trap elisions and the map capacity hint fall back to their dynamic checks rather
than consuming a bound that adds nothing.

`SignFacts` keeps the engine's block-entry states and, for each instruction inside a
block, only the bounds its transfer changes. A query walks back from the instruction to its
block entry and answers with the latest change to the register, or else the entry's bound.
It therefore holds one bound per register for each block plus one per changed bound,
rather than one per instruction and register: a straight body of 2,000 literals keeps one
entry state and 2,000 changes
(`a_straight_body_keeps_one_entry_state_and_each_instructions_changes`).

That this representation answers every query exactly as one state per instruction did is
`tested` over the probe's selection by a second retained probe, run on 2026-09-26 at
`6e249e2`, whose crate sources are `f1bab77`'s. It builds `15f540c`'s per-instruction
engine and `sign.rs` as verbatim copies beside the current ones and compares
`nonnegative_at`, `upper_bound_at` and `RangeGuards::step_fits` at every pc from 0 to the
body's length and every register, over the same 589 programs and 5,055 bodies: 111,437,991
answers, none different, and the same sweep count for every body. The answers are not
trivial: 109,672 nonnegative facts, 32,627 finite bounds, 45,719 holding guards, and a
licensed step at all 3,096 `IncrementInt` sites; 2,493 bodies take more than one sweep. The
corpus is compiled source, so on arbitrary graphs, a loop header at pc 0 or an irreducible
cycle for instance, the equality is `argued`: every transfer is monotone and both engines
sweep the blocks in the same order and join the same values at each block entry, which the
lane's second review checked with a model of both engines on 173,000 random bodies.

The first version kept one bound per instruction and register. The retained probe measured
the bytes `SignFacts` holds on each of its 5,055 bodies. The largest is `table` in two
memory fixtures, 7,202 instructions over 2,401 registers in a single block: 138,508,864
bytes at `1458d1c` and 756,106 at `f1bab77`; over all bodies the total fell from
300,184,720 bytes to 12,999,235. `NativeProgram::compile` does not compile `table` today,
but nothing in the native tier limits the size of a body it compiles, so the representation
is what bounds the footprint. The largest body the native tier compiles in that set, 693
instructions over 42 registers in 100 blocks, holds 74,213 bytes, where the first version
held 249,480. `preserved_registers` and the direct-parameter analysis still return one flag
per instruction and register, as they did before this change.

The loop-review example proves `nonnegative_at(9, 1)` with `r0` a `Bool` parameter and
converges in 7 sweeps; the `Int(2, -1)` variant and the
uninitialized-parameter variant are refused
(`the_loop_review_example_proves_the_remainder_source`,
`a_negative_literal_on_the_other_branch_is_refused`,
`an_uninitialized_incoming_parameter_is_refused`). The adversarial fixtures in
`native/sign/tests.rs` cover call writebacks with empty and non-empty paths, consumed call
arguments, tuple writes and taken places, cleanup and release, register reuse across
branches (a fact belongs to the instruction, not the register), a negation on one branch
of the alternation, cells, taken sources, nested loops, and unreachable code.

### The range guards

`RangeGuards::analyze` runs `forward` over one flag per `JumpIfIntGe(index, limit, _)`
site: the flag holds when the site's fall-through edge was taken and neither register has
been written since. The transfer is edge-sensitive: a kill of either register clears the
flag, the guard's own fall-through edge sets it and its taken edge clears it, and when the
target is the next instruction both edges reach the same successor and the flag stays
false. The join is conjunction. A guard whose index or limit is a cell never holds.
`step_fits(pc, reg)` licenses the unchecked increment at `pc` when a holding guard has
`reg` as its index, since then `reg < limit <= i64::MAX`.

The native `IncrementInt` lowering emits `iadd_imm_s` only under `step_fits`; otherwise
`sadd_overflow` with `trap_if(AddOverflow)`, exactly as `AddIntImm` does. Every `for`
shape `vm/compile/loops.rs` emits still elides the check: the exclusive range loop, the
list loop, the tombstoned map loop with `IterAdvance` at the top, `continue` to the step,
`break` to the end, and the `for inout` writeback loop
(`every_compiled_loop_form_licenses_its_step`). The guards die when the body writes the
index or the limit, including through a call writeback or by consuming it as an argument,
do not survive the exit edge, and survive `continue` and a tombstoned header.

### The disagreement found and fixed

Before this change the native `IncrementInt` lowering emitted `iadd_imm_s` with no
overflow branch while the VM traps (`vm/exec.rs`, "Int overflow in `+`"). The hand-built
`[Int(0, i64::MAX), IncrementInt(0, 2), Return(0)]` returned `i64::MIN` natively. Compiled
source could not reach it because the range loop's guard holds at every step, but the
elision was assumed rather than licensed. It now traps at pc 1 with `AddOverflow`, the same
site as the VM (`an_unguarded_increment_traps_where_the_vm_does`), while the guarded
increment still runs unchecked up to exactly `i64::MAX`
(`a_guarded_increment_keeps_the_unchecked_step_up_to_the_largest_int`). Dominic's
example traps at pc 2 with `AddOverflow` and never reaches the remainder
(`dominics_overflow_example_traps_at_the_addition`); the loop-review program's negative
variant returns `-1` natively, not `7`; and a source-level `inout` writeback that makes a
local `-6`, followed by a three-iteration loop adding that local `% 8`, prints the same
`-18` on the VM and natively
(`an_inout_writeback_followed_by_a_remainder_agrees_between_the_vm_and_native`).

### The concrete oracle

`random_programs_never_contradict_a_claimed_fact` in `native/sign/tests.rs` is an
interpreter over the integer subset with the VM's trapping semantics: `checked_*` for
`Add`, `Sub`, `Mul` and their immediate forms, division and remainder by zero trap,
`(MIN, -1)` gives remainder `0` and traps on division as the VM does,
`NegInt` traps on `MIN`, `IncrementInt` traps on overflow, `Panic` traps, and a `Call` is
an external write to `dst` and to every `Root::Local` writeback root, each drawn from
`{MIN, -1, 0, 1, 7, MAX - 1, MAX}` by forking the execution, with the argument window
becoming uninitialized. Reading an uninitialized register marks the execution malformed and
discards it; a 200-step budget discards a runaway execution; and at most 256 executions
are explored for each assignment of the parameters. Every recorded pre-instruction state
is checked, including the state before a trapping instruction: `nonnegative_at(pc, r)`
implies an `Int` at least `0`, `upper_bound_at(pc, r) == Some(h)` implies at most `h`,
`step_fits` at an `IncrementInt` implies the value is below `i64::MAX`, and an instruction
analyzed as unreachable never executes.

Programs come from a seeded splitmix64 generator, 4 to 24 instructions over 3 to 6
registers, with loops in the exclusive-range shape and optional writes to the index or the
limit, branches taken both ways, calls with a writeback to a random local, moves, takes,
borrows, releases and comparisons; parameters range exhaustively over the seven values
above and `{false, true}`. The run covers 1,024 programs across four seeds
(`0x5EED_0001` to `0x5EED_0004`), 720,572 pre-instruction states, and found no claimed
fact contradicted; 102,924 of 108,007 non-malformed executions completed, and the
test requires at least half. The seed and program index are in every failure message.

The oracle has three limits. It copies on `Borrow` exactly as the analysis does, so it
cannot see a disagreement with the VM's reference; that agreement rests on the verifier's
borrow rule. It runs programs the verifier would reject, such as a call with an empty
argument window and a writeback, so it neither needs nor tests the verifier's rules. And its
generator emits only the integer subset with calls, moves, takes, borrows and releases:
place writes, `TupleWrite`, `TakePlace`, `Cleanup`, the `List`, `Tuple`, `Concat` and
`MapLit` windows, `Closure`, `Spawn` and the take projections never occur in a generated
program, so their kill arms rest on the hand-written per-instruction expectations of
`kills_cover_every_written_register_of_every_instruction`. Extending the generator to those
shapes is not small, since it needs a model of aggregates, places, closures, tasks and
cleanup plans. It would also not be independent evidence: the model's write sets would come
from the same reading of `vm/exec.rs` as those expectations. Independent evidence would be a
trace of the registers the VM itself writes over the corpus, which needs instrumentation in
`crates/wizc/src/vm/`, outside this change.

### The gate record

On 2026-09-26 at `6c91981`, the last commit before this gate record, every command below
exited 0 on Windows, run one at a time on one target directory. The commit that adds this
section changes only this record's text, so its crate sources and tests are those of
`6c91981`:

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | no difference |
| `cargo clippy --all-targets --locked -- -D warnings`, and the same with `--features stack-profile` | no warning |
| `cargo test -p wizc --lib native::` | 100 passed |
| `cargo test -p wizc --test differential --test scalar_oracle --test vm --test in_place --test memory --test execution_contract --test call_depth_oracle --test determinism` | 176 passed, 2 ignored soaks |
| `cargo test -p wizc --features stack-profile` | 2,530 passed, 3 ignored |
| `cargo run -p wizc --example stack_profile --features stack-profile -- <report path>` | a report that passes the checks `scripts/stack_profile.py` applies, with `native.proof.sign` sampled beside `native.proof.scalar` |
| `cargo test --workspace --locked` | 2,855 passed, 3 ignored |
| `cargo test -p wizc --test law --test docs --test links` | 27 passed |
| `node scripts/check.mjs` in `site/` | 40 tests passed; `astro check` reports no error, warning or hint |
| `node scripts/generate_agent_reference.mjs --check` | the reference is current |

The ignored tests are the two long differential soaks and the self-hosting rehearsal's
nightly run. The `stack_profile` example writes its report to its first argument and exits
with an error when it has none. The first workspace run at `6c91981` was stopped from
outside after 69 of its 81 test binaries had passed, when the session running it was
restarted; the run in the table is its complete rerun at the same commit. The logs are
retained with the probe evidence. The same chain passed at `1458d1c` on 2026-09-23 and at
`6e249e2` on 2026-09-24.

The memory gate, `./benchmarks/memory/run.ps1 -Samples 5 -RequireGate -Out
benchmarks/memory/gate-2026-09-22.json`, was refused before any timing on the clean tree at
`1a5c92b`: the runner's own check that the counted run prints what the uncounted native run
prints failed on `alloc_churn`, and the base commit `61e2335` fails it the same way. The
[refused-run entry in benchmarks/memory/RESULTS.md](../../benchmarks/memory/RESULTS.md#refused-run-2026-09-22-no-record)
records the run, the bisection and what is not yet confirmed. No gate record exists for this
change: the gate stays a blocked acceptance item until the `alloc_churn` repair on
`lane/native-yield` lets it run. The seven workloads still compile natively and hold
`require_native_hot_paths` after this change
(`memory_workloads_compile_natively_with_hot_paths`).

`NativeProgram::compile` over the seven memory workloads is timed by
`memory_workloads_compile_natively_with_hot_paths` itself, not by the memory gate: in the
release profile it compiles each workload five times and prints the median under
`--nocapture`
(`cargo test -p wizc --release --lib native::tests::memory_workloads_compile_natively_with_hot_paths -- --nocapture`).
The first two columns were measured on 2026-09-22, on the base analyses and on the first
implementation at a commit before `8aa8406` that was not recorded. The last three were
measured on 2026-09-26, one after another: the final code at `6e249e2`, the base analyses
with `d43205a`'s native sources in the tree, and the final code again. The 2026-09-26 logs
are retained with the probe evidence.

| Workload | 09-22 base | 09-22 first implementation | 09-26 final | 09-26 base (`d43205a`) | 09-26 final, again |
| --- | ---: | ---: | ---: | ---: | ---: |
| recursive allocation churn | 11.50 ms | 13.76 ms | 8.48 ms | 9.23 ms | 8.29 ms |
| unique COW mutation | 4.63 ms | 7.14 ms | 3.72 ms | 3.78 ms | 3.74 ms |
| shared COW mutation | 8.31 ms | 7.60 ms | 5.14 ms | 5.60 ms | 5.37 ms |
| 100k green-thread fan-out | 7.88 ms | 7.37 ms | 4.63 ms | 4.99 ms | 4.90 ms |
| one-million-node deep drop | 4.54 ms | 8.09 ms | 4.19 ms | 4.49 ms | 4.31 ms |
| same-frame reuse | 4.21 ms | 3.17 ms | 2.87 ms | 2.80 ms | 2.58 ms |
| list/map churn | 8.16 ms | 12.44 ms | 6.28 ms | 6.93 ms | 6.17 ms |

The machine was shared with other build agents during every measurement, so these are one
machine's figures, not a variance claim. On 2026-09-26 no final median exceeded the base
median beside it by more than 3 percent, while the 2026-09-22 columns differ from each other
and from the later ones by more than that, so the analyses add no cost that stands out
from this host's variation. The sign and guard analyses add one forward fixed point each
per compiled body, `replay` applies every transfer once more, and the backward helpers
consult the kill set rather than `Op::assigned_reg`.

### What this does not settle

The verification-boundary question to Dominic stays open: the transformers and the solver
are tested, not mechanized. `scalar_kind_at` and `borrowed_list_origin` keep their
conservative active-query cycle rules. Producer tracing (`unique_reaching_assignment`,
used by `borrowed_list_origin`, `guaranteed_tree_value`, `tree_argument` and
`direct_scalar_kind_at`) now consults the kill set, so a reaching write that is not a
producer, such as a call writeback or a consuming move, yields `None`. `scalar_kind_at`
does not: it stays on reaching assignments, exactly as at the base. The first attempt put
it on the kill set too, and `native_regions_agree_on_generated_programs` in
`crates/wizc/tests/differential.rs` crashed the native tier on a generated program:
`emit_tree_take_project` and `collect_tree_schemas` ask `scalar_kind_at` about the kind a
register last carried, reading past the move or argument window that consumed it, and
map an unproven kind to the tree-object tag `SLOT_TREE_OBJECT`, so the refusal turned a
projected `Int` of `2147483648` into a handle that `TreeAggregate::into_value` decoded out
of bounds. That mapping is against
[ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md),
under which an unproven producer stays tagged and absence of proof disables the
optimization. The observed failure was a bounds-checked panic in Rust, but
`tree_field_pointer`, which JIT code uses to address a tree field, computes the address
from such a handle with no check. The repair is for the two consumers to take the field's
kind from the schema and to refuse the tree tag without a proof. It is not part of this
change: it is to be delivered under a runtime-tcb lane contract ([docs/lanes.md](../lanes.md)),
after the G-026 work that brings the native heap paths under Miri
([ROADMAP.md](../../ROADMAP.md)), pending the owner's decision. A register's fact stays
per instruction, as ADR-0107 requires; no SSA conversion was made.

A `SignFacts` query walks back from its instruction to the block entry, so Q queried
instructions in one straight block of L instructions cost O(Q x L) steps; emission has no
sequential accessor that would make each query constant.

## Sources reviewed

- Patrick Cousot and Radhia Cousot,
  [Abstract Interpretation: A Unified Lattice Model for Static Analysis of Programs by Construction or Approximation of Fixpoints](https://www.di.ens.fr/~cousot/COUSOTpapers/publications.www/CousotCousot-POPL-77-ACM-p238--252-1977.pdf),
  POPL 1977.
- Mathieu Fehr, Yuyou Fan, Hugo Pompougnac, John Regehr, and Tobias Grosser,
  [First-Class Verification Dialects for MLIR](https://dl.acm.org/doi/10.1145/3729309),
  PLDI 2025.
- Xuanyu Peng, Dominic Kennedy, Yuyou Fan, Ben Greenman, John Regehr, and Loris D'Antoni,
  [Nice to Meet You: Synthesizing Practical MLIR Abstract Transformers](https://users.cs.utah.edu/~regehr/papers/popl26.pdf),
  POPL 2026.
- [ADR-0013: Numeric Semantics](../decisions/0013-numeric-semantics.md).
- [ADR-0107: Native Optimization Follows Pointwise Proofs and Ownership](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md).
- [`SignFacts` and `RangeGuards`](../../crates/wizc/src/native/sign.rs), which replaced the
  reviewed `nonnegative_at`, and [the dataflow engine and kill set](../../crates/wizc/src/native/dataflow.rs).
- [The native preparation proofs that remain](../../crates/wizc/src/native/preparation.rs),
  where the reviewed `nonnegative_at` lived.
- [Native integer and power-of-two lowering](../../crates/wizc/src/native.rs).

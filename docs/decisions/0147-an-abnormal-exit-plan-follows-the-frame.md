# ADR-0147: An abnormal-exit plan follows the frame

- Status: accepted
- Amended by: [ADR-0152](0152-inserted-instructions-use-continuation-ownership.md), continuation ownership for inserted instructions at ADR-0145 step 5
- Amended by: [ADR-0151](0151-failed-writeback-cleanup-follows-delivery-ownership.md), return-plan contents and ordered writeback delivery at ADR-0145 step 5
- Date: 2026-09-14
- Amends: [ADR-0145](0145-wir-m-states-every-move.md), section 7 in full, the fifth bullet of
  section 8, migration step 1, and Acceptance: a call holds one abnormal-exit plan before it
  dispatches and another after, and a writeback names its own return plan
- Reaffirms: [ADR-0082](0082-linearity-is-structural.md)'s one unwind protocol, and ADR-0145's
  decision that the VM's plans for that protocol become program data
- Supersedes: none

## Problem

ADR-0145 section 7 says each instruction names one abnormal-exit plan, and that a plan is
either a scope plan or a pending-call plan. The VM does not choose plans per instruction. It
chooses one per unwinding frame, from two pieces of machine state: the frame's `pending_call`,
set when each instruction starts and cleared when a `Call` dispatches (`vm/exec.rs`
`step_instruction` and the `Op::Call` arm), and a span key carried by the panic, looked up in
the checker's `unwind_drops`. Three plans the runtime runs are not "the plan of the
instruction":

- the plan a `Call` holds after it dispatches, while its callee or builtin runs;
- the plan a caller runs when writing an `inout` parameter back fails after the callee
  returned, which today is keyed by the writeback place span, not by the call;
- the plan of a `Release` or `Jump` the ownership pass inserts.

Section 7 as written cannot be implemented as the behavior-preserving first step ADR-0145
requires without deciding where those three plans live.

A second question sat behind the first. The validator and the ownership pass receive a
per-body union of plans keyed by instruction spans. If the runtime could run a plan outside
that union, the ownership pass could move a value that such a plan later closes. A temporary
probe at `2d9efaf`, not merged, recorded every plan lookup across 2,484 tests (the library
tests and all 61 integration binaries, including the REPL, call-depth, cancellation,
resource, termination, concurrency and differential tests, the `examples/` corpus and the
fixture programs). Of 38,107 lookups at abnormal exits, 8,233 non-empty, none had a key
outside the frame's own body and none used a plan outside the union; 184 unwinds used a fresh
frame's entry parameters instead. There is no latent defect, and no counterexample program to
reduce. What the probe did show is that one plan per instruction is not enough: of 18,747
compiled writebacks, 2,886 have a place plan that differs from the call's plan by one slot.

## Program

- `defaults_and_named_arguments_keep_source_acquisition_order`
  ([`call_plans/tests.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/src/vm/compile/call_plans/tests.rs)) compiles one
  call whose pending plan at the call instruction names the seated argument owners and the
  enclosing scope, while the checker's span plan for the same expression names only the
  enclosing scope. The same instruction runs the first plan if it traps before dispatch and
  the second when its callee fails after dispatch.
- `a_failed_writeback_retains_callee_depth_through_owned_return_cleanup`
  (`depth_tests.rs`) invalidates an `inout`
  place while the callee runs, so writing the parameter back fails after return. The caller
  unwinds with the writeback place span as its key, not the call's.
- [`examples/v0.2/resources.wzi`](../../examples/v0.2/resources.wzi): `combine` opens two
  ledgers with a failing `try` between them. ADR-0145 already requires the trap-site plan at
  the second `open` to name exactly `a`; this record fixes which plan that is while the
  second `open` call is in progress and after it dispatches.

## Decision

**A frame runs its current abnormal-exit plan. The plan starts as the instruction's plan,
becomes the resume plan when a call dispatches, and becomes the writeback's return plan when
writing a parameter back fails; every such plan is program data.** ADR-0145 section 7 is
replaced by the text below.

### 7. Every instruction names its abnormal-exit plan

`Body.pending_call_drops` and the runtime's span-keyed lookup of the checker's
`unwind_drops` are replaced by program data. `Program.cleanups` becomes a list of interned
plans, each an ordered list of cleanup entries and a kind. Entry zero is the empty scope
plan.

- A **scope plan** runs its entries as listed.
- A **pending-call plan** runs the argument owners its call has already taken, newest first,
  and then its entries. It names a **resume plan**, a scope plan: the plan that applies once
  the instruction no longer holds its argument owners.

`Body.unwind` is instruction-aligned and names each instruction's plan. Lowering gives an
argument seat, `CallDefault` and `Call` the pending-call plan of the argument owners live at
that point, with the scope plan at the instruction as its resume plan, and gives every other
instruction its scope plan. Instructions that share a source span share a plan, as today.
Each `Writeback` entry names a **return plan**, a scope plan: what the caller runs when
writing that parameter back fails after the callee returned. A structural `Cleanup`
instruction names a scope plan, as today.

A frame holds its current plan and the argument owners taken so far. Its plan is set:

- to `Body.unwind` at the instruction, when that instruction starts and the frame is not
  delivering a result;
- to the resume plan when a `Call` dispatches to its callee; `CallDefault` keeps its
  pending-call plan while the default body runs, because the seated arguments stay in the
  caller;
- to the writeback's return plan when writing a parameter back fails;
- to the resume plan of the current plan when the frame enters native code;
- when native code hands frames back, to `Body.unwind` at the active frame's instruction,
  and to the resume plan of each retained caller's `Call`; a native child root entered past
  its first instruction takes the resume plan of the instruction it resumes at;
- to entry zero for a new frame.

An abnormal exit runs the unwinding frame's current plan. A frame whose first instruction
has not started runs its parameters instead, as today. The unwinding panic keeps its site for
diagnostics and for the close calls cleanup makes; the site no longer selects a plan.

The ownership pass keeps `Body.unwind` aligned through release insertion. A `Release`
inserted after an instruction takes the next instruction's plan when that plan is a
pending-call plan, and otherwise the resume plan of the instruction it follows (a scope plan
is its own resume plan). A `Release` or `Jump` on a branch edge takes the target's plan when
that plan is a pending-call plan, and otherwise the resume plan of the branch.

The `unwinding` parameter of the validator and of the ownership pass is removed. Both read
the plans from the program: the registers a body's plans own are the slots of its
instructions' plans, their resume plans, and the return plans of its calls' writebacks. The
validator refuses a `Body.unwind` of the wrong length, a plan index out of range, an entry
zero that is not the empty scope plan, a resume or return plan that is not a scope plan, a
structural `Cleanup` naming a pending-call plan, and a plan slot outside the frame.

The tree walker keeps its span-keyed lookup; this record changes the VM's representation,
not the unwind protocol ADR-0082 defines.

### Section 8, fifth bullet

The fifth bullet of ADR-0145 section 8 becomes:

- an instruction whose abnormal-exit plan omits a live `linear` owner of the frame, names one
  that is moved out or not live, or states moved paths different from the dataflow state; for
  a pending-call plan this is checked before the instruction transfers its operands, and its
  resume plan against the state after the transfer; a writeback's return plan is checked
  against the state after its call;

### Migration step 1

ADR-0145 migration step 1 becomes:

1. Program-owned abnormal-exit plans (section 7), behavior-preserving: every abnormal exit
   runs the plan the base commit's lookup runs, and the ownership pass produces identical
   bytecode. Remove the `unwinding` argument.

Step 1 keeps each writeback's return plan equal to today's writeback-place plan, byte for
byte, including the 2,886 compiled writebacks where it differs from the call's resume plan.
Whether that plan is right is judged by section 8's move-path dataflow when step 5 lands, not
changed silently in a representation step.

## Rejected

- **Split `Call` dispatch into its own instruction**, so the plans before and after dispatch
  each belong to one instruction. It changes instruction count and the fuel checkpoints, so
  cancellation lands at different points and step 1 stops being behavior-preserving. The
  native handoff asserts that a retained caller's instruction is an `Op::Call` carrying the
  delivery, and step 3's round trip to the base opcodes would need a special case. It also
  does not cover the writeback return plan.
- **Keep a span-keyed fallback for caller frames and writebacks.** The runtime would still
  consult the checker's table, so those plans stay outside the program. The validator could
  not check them, and the union would remain an unchecked promise that every key is an
  instruction span.
- **Per-instruction plan pairs** (`Body.unwind: Vec<(u32, u32)>`). Every instruction other
  than a call would carry the same plan twice, and every rewrite must realign two values. The
  second plan exists only where an instruction holds argument owners, which is exactly a
  pending-call plan, so the resume plan belongs on that plan.
- **Derive the post-dispatch plan** by deleting the argument window from the pending-call
  plan. The runtime would infer a plan instead of reading one, the pattern ADR-0145 rejects
  for moves, and the two plans are not related by window deletion alone: a pending-call plan
  also names borrowed `inout` roots and moved paths.
- **Put the resume plan in the `Call` operands.** It widens `Op`, which the native tier,
  export and the memory oracle all match, for a value only argument seats and calls need.
- **Give the writeback return plan the call's resume plan now.** It may be the correct plan
  after the call, but it differs from today's in 2,886 compiled writebacks, so step 1 would
  change behavior. Section 8 checks the return plan against the post-call state, which is
  where that question is decided.

## Interactions

- **Memory:** none beyond ADR-0145. Step 1 produces identical bytecode, and retain,
  copy-on-write clone and allocation counts are unchanged.
- **Effects:** none.
- **Authority:** none.
- **Concurrency:** a cancellation at any instruction, including an inserted `Release`, runs
  the frame's current plan, which equals today's choice. Spawn refusals and pending scope
  failures keep the plans of the frame's own instructions. No lock, atomic or scheduling
  change is added.
- **Tooling:** none. Diagnostics keep the panic site.
- **Native and component boundaries:** native code reads no plan. The VM sets a frame's plan
  on native entry and when native code hands frames back, and the handoff keeps its
  `Op::Call` assertion. The portable format and export are unchanged.
- **Self-hosting:** none.

## Migration status

This lands in greenfield incubation, before ADR-0145's step 1. No Wizzy program's meaning,
spelling or output changes, no portable artifact changes, and no pinned project exists, so no
migration epoch, targeted error or `wzi migrate` step is created. ADR-0145's other sections,
its remaining migration steps and its portable-format decision are unchanged.

## Acceptance

- Plan identity across step 1: for every abnormal exit reached by the complete test suite,
  the plan chosen from frame state equals the plan the base commit's `pending_call` or span
  lookup chooses, with zero differences, and the counts by exit source are recorded beside
  this record's baseline at `2d9efaf` (38,107 lookups, 8,233 non-empty, 184 entry-parameter
  exits). The comparison is an isolated probe, not merged.
- Bytecode identity: for every body the suite compiles, the base and the change produce
  equal code and spans, and at each instruction the resolved plan equals the base commit's
  pending plan or, when absent, the checker plan at the instruction span; each writeback's
  return plan equals the checker plan at its span; each body's plan-owned register set equals
  the base union.
- Realignment identity: for every inserted `Release` and edge `Jump`, the new plan equals the
  base commit's effective plan. At the base this covers 25,944 releases after a `Call` whose
  next instruction is not pending, 18,643 releases before a pending instruction, and 21
  pending edge targets.
- The validator refuses each malformed plan table listed in section 7, each with a fixture
  beside valid bytecode, and admits every program in `examples/` and the fixture corpus.
- Abnormal-exit tests for each plan transition: a trap at a pending `Call` before dispatch
  with a taken argument owner; a callee failure after `Call` dispatch; a `CallDefault` body
  failure; a writeback that fails after return; cancellation at an inserted `Release`; a
  native trap and a native resource limit handed back to the VM. Each has a success
  counterpart that exits normally.
- Negative controls, each applied only in an isolated checkout, are caught by unchanged
  tests: pointing a `Call`'s resume plan at its pending-call plan; pointing a writeback's
  return plan at the call's resume plan; giving an inserted `Release` the plan of the
  instruction before it.
- The complete test suite, the VM and tree-walker differential tests, the ordered
  cleanup-trace tests and the retained memory gate pass with unchanged outputs and unchanged
  retain, clone and allocation counts; `cargo fmt --all`, strict all-target Clippy with and
  without `stack-profile`, the documentation tests, the site check and the generated
  agent-reference check are clean.

## Rationale

ADR-0145 moved plans into the program so the validator could check them. A plan the runtime
switches to at dispatch, or on a failed writeback, is still a plan the runtime runs. Leaving
those outside the program would recreate the unchecked lookup ADR-0145 exists to remove.
Recording them where they arise keeps one mechanism: the resume plan lives on the pending-call
plan, because only an instruction holding argument owners needs a second plan, and the return
plan lives on the writeback, because only a writeback can fail after its call returned.

The evidence decides the shape rather than taste. The frame-state choice matched today's
plan at all 38,107 abnormal exits the suite reaches. The writeback return plan cannot be
folded into the call's plan without changing 2,886 compiled writebacks. Every inserted
`Release` that follows a pending instruction follows a `Call`, and every pending edge target
is a `Call`, so the realignment rule above covers every case the pass produces today.

## Revisit if

- The step 1 plan-identity probe finds any abnormal exit where the frame-state choice differs
  from the base lookup.
- Section 8's move-path dataflow shows a writeback return plan disagrees with the post-call
  state. A superseding record then decides whether return plans become the call's resume
  plans.
- A later instruction transfers owners in more than one stage, so a single resume plan cannot
  describe the plan after each stage.
- The tree walker adopts program-owned plans, which would make the span-keyed lookup this
  record leaves in place redundant.

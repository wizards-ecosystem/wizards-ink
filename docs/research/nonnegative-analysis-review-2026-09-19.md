# Nonnegative analysis review and reply draft

- Date: 2026-09-19
- Lifecycle: study
- Status: correspondence draft and technical review, not an accepted design change

This note records what the proposed reply to Dominic Kennedy means, which conclusions are
supported by Wizzy's current semantics and implementation, and which question remains open.
The short answer is that Dominic's overflow example does not wrap in Wizzy, but it still
exposes the need to state arithmetic and trap behavior inside the analysis. It does not
resolve whether the current loop handling is sound.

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
- [`nonnegative_at` and the other native preparation proofs](../../crates/wizc/src/native/preparation.rs).
- [Native integer and power-of-two lowering](../../crates/wizc/src/native.rs).

# ADR-0224: A Core machine is the oracle the engines are checked against

- Status: accepted
- Date: 2026-11-21
- Amends: [ADR-0204](0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md) in what counts
  toward Core coverage and what a rule id is, [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md)
  item 1 (how G-023's box is read), and [ADR-0180](0180-two-engines-with-separate-jobs.md) decision 5
  (when the tree walker goes)

## Problem

Nothing checks the engines against Wizzy's written rules. Both engines take their cleanup plans from
the same checker tables (`drops`, `unwind_drops`, `pre_call_drops`, `writeback_drops` in
`crates/wizc/src/check.rs`): the bytecode compiler builds its plans from them, and so does the tree
walker, which also shares the VM's value layer and builtins. A cleanup defect in those tables is
therefore agreed on by every engine, and the WIR-M validator compares the sets a plan closes, not their
order. The law programs under `crates/wizc/tests/programs/laws/` have expected output that was
blessed from the VM, so they record what the VM does rather than what Core says. The small-step
reference the M1 gate was held on left the tree on 2026-11-14, and what it held was one template
program and a private mini-language, not Core.

## Program

[`core/a_failing_close_never_closes_its_own_argument_again.wzi`](../../crates/wizc/tests/programs/core/a_failing_close_never_closes_its_own_argument_again.wzi)
panics inside `close(o: Outer)` and must then close `o.inner` once and never `o` again
(`[S-CLOSE]`, `[R-UNWIND]`).
[`laws/a_panic_inside_an_inout_call_writes_nothing_back.wzi`](../../crates/wizc/tests/programs/laws/a_panic_inside_an_inout_call_writes_nothing_back.wzi)
panics while a call holds `&pair.first`: the callee closes its working copy, nothing is written back,
and the caller closes its other owners newest first (`[R-CALL]` step 6). Before this record both
expected outputs came from the VM; now the oracle derives each from the rules alone, and the corpus
fails if the VM and the oracle disagree.

## Decision

`crates/wizcore` is Wizzy Core as an abstract machine that runs: a workspace crate that depends on
nothing but `std`, whose every step applies one rule of `docs/formal/core.md` and records its id,
over Core terms, with its own values, its own primitives and cleanup plans built from its own store
by `[S-CLEANUP-PLAN]`. It carries the ghost tags of
[arguments.md](../formal/arguments.md#ghost-identity-and-owners) law 3 and stops, naming the rule and
the redex, when no rule applies (T1), when a step reads a hole (T4), when a linear leaf has other than
one owner (T10), and when a leaf retires twice or not at all (T11). Its input is an elaborator,
`crates/wizc/tests/support/elaborate.rs`, from the real front end's checked program to Core terms by
the rows of §4; it reads what the program says (resolutions, types, capture lists, declarations) and
never the checker's ownership products, which a review at that one file holds to. The corpus runner
runs every program that claims a rule and a deterministic third of the rest on the oracle in the
commit tier, and every `run` program in an ignored sweep with the owner count taken as it goes. A
program the elaborator cannot express is outside the oracle's coverage by name, mechanically, from
the constructs it uses; one inside must produce the VM's standard output, standard error and exit
code. This amends three records. ADR-0204: the rule ids are the typed enum `wizcore::Rule`, shared by
the corpus gate and the oracle, so a rule that does not exist cannot be named; a covered program's
claimed dynamic rules that the oracle implements must have fired, and every rule the oracle
implements must fire in some program it runs. ADR-0213 item 1: the Core-reference half of G-023 is checked again, for the fragment the oracle covers and no further: the sequential and cleanup rules, 23 of the 265 corpus `run` programs when this record was written. Native regions are not checked by the oracle; they stay checked by the VM-versus-native differential and the engine-settings sweep. The box's narrower reading widens as the oracle's coverage does. ADR-0180 decision 5: the tree walker is deleted when the oracle covers the
primitive relation, interfaces and full failure rendering, its stage 3, because it shares the VM's
value layer and the checker's tables and is no independent check; it stays until then. Core states
the fuel slice, 4,000 units, in `[R-SCHEDULE]`, so a scheduling decision can be checked against law.

## Rejected

- **Reviving the deleted reference.** It modelled one template program and a private language, so a
  new construct or a cleanup in a different order was invisible to it.
- **The tree walker as the oracle.** It interprets the AST, not Core, and imports the VM's value
  layer, heap and builtins and the checker's cleanup tables: every defect the two share passes it.
- **WIR-M or bytecode as the oracle's input.** That input already holds the ownership pass's
  decisions and the plan tables, which are what the oracle exists to check.
- **Its own parser and checker.** That doubles the largest part of the compiler to re-test what the
  formatter round trip and the checker's own `check-fail` corpus already test. The parser and
  lowering stay shared for corpus programs, a stated limit that the generated programs' twin terms
  close later.
- **A Lean model first.** Its value is proofs, which the theory track has not scheduled, and it adds
  non-Rust tooling to the commit tier. The serialized terms, the rule ids and the monitors' statements
  are what a later model reuses.
- **Single-sourcing the law (a DSL that prints `core.md` and generates the machine).** `core.md` is
  hand-written law that propositions and arguments cite by sentence, and ADR-0085 keeps Rust
  behaviour out of the definition; one id space gives the cross-reference without inverting that.

## Interactions

- **Memory:** none; the oracle's sharing is std's `Rc`, and T3 says copy-on-write is not observable.
- **Effects:** none; no program changes meaning.
- **Authority:** none in this stage; capabilities and host families are outside the oracle's
  coverage until it consumes recorded host replies.
- **Concurrency:** `[R-SCHEDULE]` now names the slice and where fuel is consumed, which the VM
  already does; tasks, scopes, channels and supervision are outside the oracle's coverage until its
  scheduler stage.
- **Tooling:** a new crate, a test-support elaborator, an oracle comparison in the corpus runner and
  an ignored sweep; the corpus prints how many programs the oracle covered and why the rest are
  outside.
- **Native and component boundaries:** `[P-NATIVE]` and `[P-COMPONENT]` are refused by name; the
  oracle never models a foreign library or a component guest.
- **Self-hosting:** the self-hosted compiler is checked against the same oracle through the corpus.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No program changes
meaning, no pinned project is affected, and no migration epoch is created.

## Acceptance

`every_program_behaves_as_recorded` in `crates/wizc/tests/corpus.rs` fails when a sampled program
inside the oracle's coverage disagrees with the VM, when the oracle stops at a monitor, when a covered
program claims a rule the oracle implements and never fired, and when a rule the oracle implements
fired in no program it ran; `every_covered_program_agrees_with_the_oracle` runs every `run` program
with the owner count taken as it goes.

## Rationale

The WebAssembly specification's reference interpreter, written from the specification's rules and
used as the oracle for every engine, is the arrangement that catches the defects engines share, and
running a semantics on real and random programs found errors in every model PLT Redex was tried on
(Klein et al., POPL 2012). An oracle that shares no table with the engines turns every law program
into a real differential, and a monitor that names the rule and the term makes a failure say which of
the engine, the oracle and the law is wrong.

## Revisit if

The oracle cannot keep its coverage without importing an engine's tables or values, or it becomes too
slow to run in the commit tier at the sample this record sets; either reopens how it is built, not
whether the engines answer to Core.

**Amended 2026-12-22 (decision, the tree walker).** The oracle covers what this record asked of it before the tree walker could go, and the walker is deleted.

- The primitive relation: the oracle runs every builtin and every capability operation except the one that gives a `test` block its authority, which no `run` program can reach.
- Interfaces: calls through a bound and through a conformance run on the oracle.
- Full failure rendering: a judged program must produce the VM's standard output, standard error and exit code, so its stack, its suppressed causes and a hole's message are compared.

The full sweep judges 543 of the 554 `run` programs, all 543 agree with the VM (`tested`), and it fails below that number. The other 11 are 10 solution modules under `generated/problems/`, which have no `main`, and one program whose string passes the guest memory budget. That budget is an engine's limit and not a rule of Core, so the VM and native code are compared on that program instead. The generated differential also runs every program it makes on the oracle, where the walker used to be a party.

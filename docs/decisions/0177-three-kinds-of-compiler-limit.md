# ADR-0177: Three kinds of compiler limit

- Status: accepted
- Date: 2026-11-02
- Extends: [ADR-0143](0143-the-compiler-owns-its-incremental-state.md) (what a cache hit charges),
  [ADR-0121](0121-an-inferred-type-has-a-ceiling.md) (the type ceiling is one program limit among
  several)
- Closes: the question the [M1 declaration record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/milestone-declarations-2026-10-29.md)
  left open under G-024, whether the program cell records the check's bill and replays it on a hit
- Extended by: [ADR-0227](0227-inhabitation-is-a-program-limit.md) (inhabitation patterns are a program limit)
- Amended by: [ADR-0219](0219-a-request-meter-is-charged-in-thread-local-batches.md) (request
  meters are charged in thread-local batches; a stop raised on another thread is seen within one batch)

## Problem

`CompilerLimits` is one flat profile, and it asks two different questions with one mechanism: is
this program acceptable, and may this request continue. A cold `wzi check` and an editor session
pay very different amounts for the same answer. In the retained record at `80cf76c`, the regular
100K workload's cold open charged 383,297,806 `work`, a one-token edit 103,163,073, and a revert to
the spare version 64,872,164
([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-10-29.json)).
So a session can hold a program that a restart would stop on `work`, and nothing said whether that
is a defect. The M1 declaration recorded the open half of this: should a hit replay the check's
whole bill, so that every path pays the cold price? That also left `diagnostics` undefined across
paths: by a reading of the code at that revision, it counted what a path created and not what its
answer held.

## Program

The doubling program of [ADR-0121](0121-an-inferred-type-has-a-ceiling.md) is a program limit.
The session of [ADR-0143](0143-the-compiler-owns-its-incremental-state.md)'s Program, which opens,
edits and reverts through the public `Session` API, is what a request limit has to stay honest
about.

## Decision

**A compiler limit is one of three kinds, and each kind means one thing.**

1. **Program limits are verdicts, and they are structural:** nesting, type size, source bytes,
   modules and import edges. Each depends only on the sources and the declared
   profile, so every path under one profile answers the same. Modules and import edges count the
   program an entry reaches, in program order, so the limit named is the same on every path too, and a
   module the entry does not reach is not counted even when the same request checks it.
   [Chapter 9](../spec/09-modules.md#program-limits) states them and defines that order.
2. **Answer limits count what the answer contains, on every path:** `diagnostics` and
   `answer_bytes`. An answer reused from a cell is charged for what it holds, as a freshly computed
   one is. `diagnostics` counts what one checked program's answer holds: each check a request runs
   starts that count at zero, and a program opened or edited starts it before its sources are
   analyzed, so that analysis counts with that program alone. When the check ends, its count is set
   to exactly what its answer shows, by the one definition the answer is rendered from: each
   module's syntax diagnostics, without a lexer complaint inside a retracted interpolation hole, or
   its lowering's when its syntax shows none, then its table. Its phases charge that same set as
   they run: the lexer's complaints inside an interpolation hole are a speculation charged when the
   parser keeps the hole, and lowering's are a speculation when the syntax shows any, so a cold
   check whose answer fits the limit runs to completion. The lexer records the hole each complaint
   was made in and the hole each hole is nested in, and the parser records only the holes whose own
   reading failed; a complaint is retracted when its hole, or any hole enclosing that one, is not
   parsed, so neither the parser's path nor its recovery decides it. A lexing, a parse or a lowering
   given as the answer is made as a speculation and charged for the diagnostics it holds. A
   speculation, such as a checker transaction or a parser lookahead, is charged no answer limit,
   while its `work` and `storage` are charged as usual; what it keeps is charged once no speculation
   encloses it. An editor query reads text it does not publish when it checks a candidate to plan a
   completion, a fill or a rename, lexes the prefix before a position or the head before a member
   access, or reads an unsaved edit for its imports; each of those is a speculation, and an
   `impossible` prefix verdict is charged for the one diagnostic its argument holds. Every attempt
   the REPL makes while it reads and answers an entry is a speculation too, so the entry is charged
   once, for the diagnostics and bytes of the rejection it gives. What an accepted entry prints, a
   panic report and an execution error come from running the guest program after the compiler's
   answer is published; they are execution output, which no answer limit counts. A request that
   checks several versions or programs, as `wzi fix` does when it applies canonical names, counts
   each answer alone, and so does an authority transition for each version it returns. A reply that
   merges several answers, as an editor's diagnostics after an edit to a shared module do or an
   authority transition's two versions, is bounded by `answer_bytes`.
3. **Request limits protect the host:** `work`, `storage`, `operation_source_bytes`, `program_targets`,
   cancellation and allocation failure. They measure what this request really does: a program has
   one target, so `program_targets` counts the distinct programs one request admits. They are never verdicts and are
   never cached. A hit on a published program cell stays a read and replays no whole-check bill,
   which closes the question G-024 left open.

Under one compiler and one profile, an editor and a cold CLI report the same verdicts and the same
diagnostics. They can differ near a request limit: a session may keep working on a program whose
cold check would stop on `work`, and a caller that sets a low `work` can be refused what a generous
caller is given. Such a stop says it is about the request: `compiler operation exceeded its declared
resource limits`, followed by the limit that fired and its value, with the code
`compiler-budget-exceeded`, and it publishes nothing. A stop at a program or answer limit says so
instead, with the code `compiler-program-limit` or `compiler-answer-limit` and a message that names
the limit and its value. `LimitField` decides the kind. The JSON form of every such stop also carries
the whole profile it ran under.

**The option not taken is a per-definition cost ceiling:** a bill stored with each definition's
result, a pure function of its key, with a ceiling scaled to its source size. It is added only if
hostile input escapes the structural limits. No system surveyed for this record ships that form.

## Rejected

- **A per-definition cost ceiling, now.** It would be a verdict made from a meter, so verdicts would
  move whenever the checker's costs moved. The nearest shipped mechanisms are narrower. Lean's
  `maxHeartbeats` is "per command", with reuse that its own source
  calls "only an approximation" for heartbeats. TypeScript's instantiation limit applies "during the
  checking of a single expression or statement", and its issue 32573, where `tsc` errs and `tsserver`
  does not, was attributed in that thread to check order. Zig stores a memoized call's branch count
  and adds it on a hit, which makes its bill exact for that call, under its branch quota.
  None of them stores a ceiling with each result, and the survey was a handful of systems, not a
  census.
- **Replaying the whole-check bill on a hit, or billing every path as cold.** It charges work nobody
  did, which ADR-0143 already called "a proxy for hidden state". It would also leave an absolute total
  that trips on honest growth.
- **A cold shadow check in the editor.** Exact, late and costly: it spends the host's time to
  reproduce a stop that protects the host.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries:** none. The guest
  call-depth budget of [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) is an execution
  limit, outside this record.
- **Tooling:** [docs/design/tooling.md](../design/tooling.md#declared-compiler-profile) marks each
  field's kind. No flag or field changes. Source bytes, modules and import edges are
  verdicts that reach a caller as the typed `compiler-program-limit`, not located in a source. Nesting
  and type size are located diagnostics.
- **Self-hosting:** metered values stay out of the specification, because the M4 compiler changes the
  meter. The structural limits are in it.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program's meaning changes.
The accounting version stays 1: it names the units a bill is counted in, not the bill's values,
which have moved with the checker under it since it was introduced. A check's `work` does move here:
a check on a hit or a miss also pays for counting the diagnostics its answer shows, one unit per
module, one for its frontend and one for each diagnostic it walks, and no whole-check bill is
replayed. When its lexer made complaints inside holes, each lexical complaint it walks also pays
floor(log2 k) + 2 units to find whether it was made in a hole, among the k made there. One made
there then climbs from its hole through the holes enclosing it, paying floor(log2 n) + 2 at each to
look for it among the n unparsed ones, which the parse sorts once, and floor(log2 h) + 2 to find the
next enclosing one among the h holes the lexer opened. A parse with complaints made inside holes
walks those once more at one unit each plus that climb, to charge the ones its kept holes hold.

## Acceptance

`declared_limits_refuse_exactly_and_deterministically_on_generated_programs` in
`crates/wizc/tests/differential.rs` pins a cold request's exact refusal, and
[`crates/wizc/src/compiler_control/tests.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/src/compiler_control/tests.rs) pins the stop's code and message. `an_edit_past_the_import_edge_limit_is_refused_as_a_cold_check_is` in
[`crates/wizc/tests/incremental.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/incremental.rs) pins one program limit answering the same on open, edit and cold, and
`every_round_of_a_fix_counts_the_edges_of_one_program` in [`crates/wzi/tests/compiler_limits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wzi/tests/compiler_limits.rs) pins it across the
versions one request looks at, as `an_edit_shared_by_two_programs_counts_the_modules_of_each_alone` does across
the programs one request admits. `a_program_over_import_edges_stops_while_loading` in
[`crates/wizc/src/project/loading/tests.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/src/project/loading/tests.rs) pins the loader stopping at the same verdict, and
`a_program_limit_names_one_field_from_a_file_and_from_its_project` in [`crates/wzi/tests/compiler_limits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wzi/tests/compiler_limits.rs)
pins program order naming one limit from an entry file and from its project. The `diagnostics` limit
counting one way on open, edit and reopen is pinned by a test beside that fix, and
`a_fix_counts_the_diagnostics_of_the_one_answer_it_gives` in [`crates/wzi/tests/compiler_limits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wzi/tests/compiler_limits.rs) pins
a request that checks twice counting each answer alone.
`a_program_is_what_its_entry_reaches_counted_in_program_order` in
[`crates/wizc/src/check/standalone/tests.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/src/check/standalone/tests.rs) pins program order where held order differs and a held
module outside the entry's program, through a supplied program and through
`check_modules_with_request`. `an_entry_is_charged_only_for_the_answer_it_gives` in
[`crates/wizc/src/repl/tests.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/src/repl/tests.rs) pins the REPL's discarded attempts and a committed checker transaction
inside them charging no answer limit. `an_editor_probe_is_charged_no_diagnostics` in
[`crates/wizc/src/api/tests.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/src/api/tests.rs) pins a candidate check, a member access cold and repeated, and an
edit's imports, and the prefix tests in [`crates/wizc/src/api/prefix/tests.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/src/api/prefix/tests.rs) pin each verdict
charging exactly the diagnostics it holds.

## Rationale

Separating the two questions gives each a test someone can apply. A verdict must not depend on
history, and a request limit must depend on what the request did. Bazel's Skyframe draws the same
line: a persistent error "is completely deterministic in terms of the node's Skyframe dependencies"
and "may be cached", while a transient one is reevaluated. DICE's `validity` does the same for a
value "that won't be re-used on subsequent computations". GHC sets its tick limit "as a multiple of
the program size", though that limit is about the optimiser and not checking. rustc's
`recursion_limit` and `type_length_limit` are structural limits a crate sets. The cost of this choice is stated
plainly above: near `work`, two tools can disagree about whether they stop, never about what the
program means.

All quotations are from the sources as read for this record:
[Lean CoreM](https://raw.githubusercontent.com/leanprover/lean4/master/src/Lean/CoreM.lean),
[TypeScript PR 32079](https://github.com/microsoft/TypeScript/pull/32079) and
[issue 32573](https://github.com/microsoft/TypeScript/issues/32573),
[the Zig commit](https://github.com/ziglang/zig/commit/9cf8a7661f34e764f785583a3028429e2a700d20),
[SkyFunctionException](https://raw.githubusercontent.com/bazelbuild/bazel/master/src/main/java/com/google/devtools/build/skyframe/SkyFunctionException.java),
[DICE's key](https://raw.githubusercontent.com/facebook/buck2/main/dice/dice/src/api/key.rs),
[the GHC optimisation guide](https://downloads.haskell.org/ghc/latest/docs/users_guide/using-optimisation.html)
and [rustc's limits](https://raw.githubusercontent.com/rust-lang/rust/master/compiler/rustc_interface/src/limits.rs).

## Revisit if

Hostile input escapes the structural limits, which is the trigger for the option not taken. A package
or shared cache starts serving `wzi check`, since a CLI check then stops being always cold and
the difference between a cold and a warm answer reaches more callers. Or a person's real program
meets a program limit: as ADR-0121 says, the limit is then wrong and not the program.

**Amended 2026-11-21.** [ADR-0219](0219-a-request-meter-is-charged-in-thread-local-batches.md) charges
`work` and `storage` from a per-thread allowance drawn from the request's meter and never past its
limits. A request limit still refuses at the unit, names the same field and reports exact usage, so the
Acceptance above stands. A cancellation or other stop raised on another thread is seen at the next poll
or within one batch of charges, at most 1,024 `work` units or 65,536 `storage` bytes.

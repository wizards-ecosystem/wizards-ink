# Pre-bootstrap readiness — 2026-08-29

> **Archived 2026-09-06.** A closed audit, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

What stands between the current tree and starting the v0.4 self-hosted compiler. This is
the syntax-lock exit audit the [syntax-lock handoff](syntax-lock-handoff-2026-08-26.md)
asks for under "decided but not implemented", run as three independent passes against the
spec plus a full compiler written in Wizzy. ADRs and normative design remain authoritative;
this records evidence and state.

> **Closed.** Every item under "What remains before the boundary" and every friction
> finding this project intends to take were taken on 2026-08-29 and 2026-08-30, by
> [ADR-0089](../../decisions/0089-characters-convert-to-code-points.md) through
> [ADR-0096](../../decisions/0096-a-leading-operator-continues-its-line.md) plus the `inout`
> unwind fix and the interpolation-hole recovery. The
> [pre-bootstrap handoff](pre-bootstrap-handoff-2026-08-29.md) records which record closed
> what, and what was deliberately refused.

## Method

Four independent passes, none of them by the author of the code under test:

- an adversarial soundness pass: 60+ hand-written exploit programs against the type,
  ownership, effect, and concurrency systems, run on both backends;
- a spec-to-implementation conformance pass over all thirteen spec chapters, ~60 probes;
- the [graded problem catalogue](../../../generated/problems/) taken from 12 records to 36
  under [ADR-0068](../../decisions/0068-leetcode-evidence.md)'s two grading axes;
- a **self-hosting rehearsal**: a complete toy-language compiler written in Wizzy
  ([generated/selfhost/](../../../generated/selfhost/)), 2,213 lines over 9 modules, lexer to
  parser to resolver/checker to evaluator, with structured diagnostics and 44 tests.

The rehearsal is the load-bearing one. A catalogue problem answers *is Wizzy able to*; a
compiler written in Wizzy answers the question v0.4 actually asks.

## What was fixed here

**Cleanup-slot unification**, the first of the two engine tranches the
[pre-package handoff](pre-package-handoff-2026-08-29.md) names before the boundary. The
VM's `Op::Cleanup` and unwind cursor read the slots they cleaned while the interpreter took
them, so one set of checker drop tables ran under two ownership disciplines. Both VM sites
now consume, matching the interpreter: the abandoned owner moves into the cleanup plan
instead of being copied beside it, so `close` sees the same uniqueness on both backends.
Pinned by `an_abandoned_owner_moves_into_its_cleanup`.

**Statement-raised traps ran no cleanup at all.** A failing `assert`, an out-of-range
store (`xs[99] = 5`), and an overflowing compound assignment (`big += 1`) all raise at the
*statement* span, and [check/linear.rs](../../../crates/wizc/src/check/linear.rs) recorded an
unwind plan only for expression spans. Every live resource leaked. Because `wzi test` is
built out of `assert`, every failing test leaked every handle it held.

The root cause ran deeper than the missing plan. Once the plans existed the VM crashed,
because [vm/memory.rs](../../../crates/wizc/src/vm/memory.rs)'s release pass knows only about
`Op::Cleanup` slots: `Op::Panic` has no successors, so liveness proved the resource dead on
the CFG edge into the failing branch and freed it before the panic. The pass now also pins
the registers an unwind plan owns. A trapping instruction hands that plan its owners, so
those registers are in use there however dead normal flow makes them look. The two backends
also name the raise differently, the VM by the statement and the tree walker by the place
it was writing, so the checker plans both spans. Pinned by
`a_failed_assertion_closes_what_it_leaves` and `a_trapping_store_closes_what_it_leaves`,
both through the both-backend `run_both` harness.

**A scope retired its threads in linear time each.** `retire` removed a finishing thread
from its scope's ledger with `children.retain(...)`, a full scan, so a scope holding *n*
threads paid *n* per retirement. Bisection pinned the cost to `7f122c9`: `cd619af` measures
the 100,000-thread fan-out at 81.7 ms and `7f122c9` at 126.9 ms, and every commit since
inherited it. A retiring thread now clears its own recorded place, and the holes compact
once they outnumber the live threads, so cancellation order and memory are unchanged.
The workload went from 126.8 ms to 49.3 ms, from 2.286× Go to 0.882×, and that row of the
performance gate now holds.

**`wzi effects`, `wzi doc`, and the `dead-effect` fix-it said "pure".**
[spec/05](../../spec/05-functions.md) states a bare signature is "a compiler-verified proof of
authority freedom, **not** referential purity", and [spec/13](../../spec/13-effects.md) quotes
the exact output `run — authority-free + whatever f does`. Three user-facing surfaces
contradicted the chapter that specifies them. They now render what the spec quotes.

**Three spec examples called functions that do not exist**: `reverse` in
[spec/02](../../spec/02-bindings-and-mutation.md) and [spec/03](../../spec/03-types.md), and
`for_each` in [spec/05](../../spec/05-functions.md). They were the only worked demonstrations
of, respectively, mutating a list slice through an inout path and of the non-escaping
capture rule. Both now use real prelude operations (`sort` and `map`).

## The two hard bootstrap blockers

Both found by the rehearsal, both reproduced independently. **Both are closed**, by
[ADR-0089](../../decisions/0089-characters-convert-to-code-points.md) and
[ADR-0090](../../decisions/0090-integer-arithmetic-answers-on-request.md); the diagnoses that
follow are what those records were written against.

**1. A Wizzy lexer cannot implement Wizzy's own lexical spec.** There is no conversion
between a character and its code point. The prelude has `chars`, `byte_count`, and
`byte_slice`, and nothing else; `ord` and `chr` do not exist.
[spec/01](../../spec/01-lexical.md) requires the escape `\u{XXXX}`. Decoding it needs
hex-digit to integer and integer to character. The first can be faked with a match over
hex-digit strings; **the second cannot be expressed at all**, because nothing constructs
the character `"A"` from the number 65. `wizc`'s lexer cannot be rewritten in Wizzy until
this exists.

**2. The compiler cannot survive its own input.** `Int` overflow traps and traps are not
catchable, so a `Result`-returning fold cannot contain one:

```
fn fold(a: Int, b: Int) -> Result<Int, String> { Ok(a + b) }
```

called at `Int` max panics and kills the process. A compiler that constant-folds or
evaluates a `const` expression from untrusted input is killed by that input. The rehearsal
worked around it with 45 hand-written lines of `checked_add`/`checked_sub`/`checked_mul`/
`checked_div`/`checked_neg`, guarding against `int_max`/`int_min` before every operation.
Getting `checked_mul`'s four sign cases right by hand is not where a bootstrap should spend
its correctness budget.

Softer, same family: guest recursion is capped at 4,000 frames on both backends and the cap
is an uncatchable panic, so a self-hosted recursive-descent parser must count its own depth
and refuse first. That limit is now normative in [spec/07](../../spec/07-errors.md), which is
what lets a parser budget beneath it.

## The worst friction, ranked

**Always-on interpolation made embedded source nearly unwritable, and failed badly.**
Closed by [ADR-0091](../../decisions/0091-raw-strings-are-a-word-prefix.md). A compiler is a
program about programs, so it embeds source in tests, fixtures, and messages that quote
code. Every `{` and `}` in all of it doubled, and there was no raw-string form by design.
The failure mode was the problem: an unescaped brace did not report a brace. The lexer
entered hole mode and parsed the embedded program as Wizzy, so a missing `{` produced
fourteen cascading errors including `error[no-semicolons]: Wizzy has no semicolons`
pointing *inside a string literal*. It also reached the lexer being written, where `"{"`
was unwritable and the arm matching a brace had to be spelled `"{{"`. Both independent
passes raised this without seeing each other's work.

`raw"..."` and `raw"""..."""` answer the unwritability, and the cascade with it wherever
embedded source now lives. **The cascade is closed too**: a hole the parser cannot read as
an expression is now one `error[unparsed-hole]` at its brace, with a fix-it that doubles
both, and the lexical complaints about the text it skipped go with the reading that
produced them. The seven-error reproduction is one error.

**UFCS stops at the module boundary.** `p.area()` resolves only against the current module
and the prelude; an imported `pub fn` is never a dot-call candidate. This is deliberate
(`crates/wizc/tests/overloads.rs`), but [spec/05](../../spec/05-functions.md) describes
candidacy as "in-scope functions" with no module restriction, and its only worked
disambiguation, `geometry.area(x)`, is a collision that cannot occur. A self-hosted
compiler is almost entirely cross-module calls, so nearly every dot-chain in it becomes
prefix-call form. Prelude functions do chain everywhere, so the rule a reader infers from
the corpus is wrong. **This needs a decision, not a doc edit**: either the spec states the
module-local rule, or UFCS crosses the boundary.

**Imported enum variants must be triple-qualified.** `binding.Enum.Variant`, with no
selective import and no per-type alias. In a compiler, cross-module enum matching is the
main text, not a corner case: a single rehearsal match arm ran to 89 columns of which 60
were qualification.

**`Map.remove` was O(n).** Closed by
[ADR-0095](../../decisions/0095-removing-a-map-entry-is-constant-time.md), which is the
representation change this paragraph asks for. `WzMap` is a `Vec` of entries plus a `HashMap` index; removal
does `Vec::remove` and then walks every index entry to decrement the positions above the
hole. Measured at a fixed 20,000 operations: 249 ms at 4,000 entries, 719 ms at 8,000,
2,753 ms at 16,000. A scoped symbol table inserts and retracts constantly, so this makes it
silently quadratic, and no amount of careful Wizzy reveals it to the person writing the
compiler.

A targeted repair was tried and **reverted**: re-indexing only the suffix behind the hole
is much faster when the last key leaves, which is what a scope leaving a symbol table does,
but much slower for front removals, because each entry costs a hash lookup where the old
full-index walk costs a pointer step. The honest fix is a representation change, and it is
not free: O(1) middle removal is incompatible with the index-based `for` protocol, since
`iter_element(value, at)` needs O(1) access by logical position. Getting both requires
either a cursor-based iteration protocol for maps or lazy compaction, and the insertion
order guarantee in [spec/03](../../spec/03-types.md) has to survive it. That is an ADR, not a
patch.

Also recurring across the catalogue: no list concatenation in any spelling, no sized or
repeated `List` constructor (four DP records open with a fill loop), no character
classification or digit conversion, no value-returning `sorted`, no map entry API, no
binary search, no `index_of`, and line continuation that covers only `.` and `?.` so a
wrapped boolean chain is a parse error.

## What resisted attack

Worth recording, because it is the larger half of the result. The adversarial pass could
not construct a use-after-free, a double-close, a double-observation, or an authority
escape. Linearity (double move, partial move and reassembly, conditional move, move in a
loop, closure capture, move out of `inout`) held; structural cleanup order held for
structs, tuples, enum payloads, `List`, `Map`, and lexical bindings; effect laundering was
blocked at closure creation and through parameter forwarding, generics, `List` literals,
`push`, and `inout`; `inout` exclusivity, COW and slice write-through, escape analysis,
exhaustiveness with witnesses, structured-concurrency scope waiting on every exit path, and
ADR-0088 deterministic scopes all held. **No backend divergence was found anywhere**, by
any of the four passes, on any program.

The rehearsal's positive findings matter for v0.4 specifically: a recursive AST needs no
`Box`, `Rc`, or `RefCell`, directly recursive enums check without indirection, value
semantics make lexical scoping in an evaluator free (a block's bindings die with the copy
the block ran on), exhaustiveness caught every missed case, and the type checker never let
a genuine mistake reach runtime.

## State

`cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, and
`cargo test --workspace` are clean at 985 tests. The seven memory workloads still compile
and run on the native tier with unchanged checksums, so the hot-path verifier still holds
over the release-pass change.

## What remains before the boundary

1. **The performance gate rerun is done; all seven rows hold**, with a retained schema-2
   record in
   [benchmarks/memory/gate-2026-08-30.json](../../../benchmarks/memory/gate-2026-08-30.json).
   Recursive allocation churn originally missed at 1.816×. Its guest counters obscured a
   separate native-representation cost: each fresh VM state regrew the flat aggregate
   field arena even though the compiled program was reused. ADR-0107 keeps states isolated
   and returns one cleared high-water buffer to the program only after the final shared
   storage handle dies. The authoritative rerun measures that row at 0.839× Go with the
   same 614,002 balanced guest allocations and frees.

   Running the gate at all required fixing `run.ps1`, which could not execute under Windows
   PowerShell 5.1, the shell its README names. `$ErrorActionPreference = "Stop"` turns
   anything a native command writes to stderr into a terminating error, and cargo reports
   build progress there, so a clean build aborted the script. Native calls now run through
   one helper that judges them by exit code.
2. **Cleanup-slot unification.** Done here.
3. **A panic inside a callee holding an `inout` linear value leaked it in both frames.
   Done.** The callee marked a linear `inout` parameter `Ownership::Borrowed` and excluded
   it from its own unwind plan, on the reasoning that the caller still owns it; the
   caller's register was moved out at the call, and the writeback that fills the hole runs
   only on a normal return. The ownership threading `x = f(x_owned)` had no unwind arm, so
   neither frame closed the value. The Core relation already says which frame owns it:
   `[R-CALL]` step 6 has an abnormal exit write nothing back, because "the taken values are
   owned by this frame and its structural cleanup closes them while the caller is also
   unwinding". A taken linear `inout` now joins the frame's block and its unwind plans, and
   nothing else changed: normal exits still write back and still never clean it. One
   consequence is visible in signatures, and it is the same one an owned linear parameter
   has always had: a function that borrows a linear value carries its `close`'s authority,
   because a panic there is the last frame holding it. Pinned by
   `a_panic_closes_what_it_borrowed`, nested case included, through `run_both`.
4. **The three blockers above. Done**, by
   [ADR-0089](../../decisions/0089-characters-convert-to-code-points.md) (`code_point` and
   `character`), [ADR-0090](../../decisions/0090-integer-arithmetic-answers-on-request.md) (a
   `checked_` partner for every trapping numeric operation, and the call-depth limit made
   normative), and [ADR-0091](../../decisions/0091-raw-strings-are-a-word-prefix.md) (`raw` as
   a string prefix). The rehearsal's conclusion was that these three close both hard
   blockers and the worst friction, and that everything else it found is real but
   survivable. Everything else it found was taken the day after, and the
   [handoff](pre-bootstrap-handoff-2026-08-29.md) records which record closed each: the
   module boundary UFCS decision, imported-variant qualification, `Map.remove`'s
   complexity, the missing collection operations, and the diagnostic cascade above.

The rehearsal itself is untouched. It is evidence of what the language made hard to say,
so its forty-five hand-written lines stay where they are; what the new surface deletes is
the need to write them again. It does still build: a module that defines `checked_add`
itself keeps its own, because the prelude is the fallback and never the winner, which is
the compatibility question adding eleven names raises and answers.

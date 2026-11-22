# ADR-0204: The Core gate is an exhaustive match and corpus coverage

- Status: accepted
- Date: 2026-11-15
- Amends: [ADR-0085](0085-the-core-gate-is-an-executable-relation.md) in how its gate is checked,
  [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md) in
  decision 5 and the `core_law.rs` sentence of its acceptance, and
  [ADR-0042](0042-theory-sequencing.md) in where decision 3 puts an `argued` case
- Amended by: [ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md) in what
  a rule id is and what counts toward coverage

## Problem

ADR-0085 makes Wizzy Core the executable relation for the shipped surface and says its gate "is
checked by the foundation law matrix and a test": every `specified` property names its rule
sections and fixtures, and every shipped construct appears in the elaboration/rule index.
ADR-0174 decision 5 froze the matrix and left `crates/wizc/tests/core_law.rs` as the one check.
That test parsed `docs/formal/core.md` and `docs/formal/core-index.md`. The repository's test
rules now forbid both halves of it: docs never fail a build, and no test reads prose
([AGENTS.md](../../AGENTS.md)). `core_law.rs` left in 473bcc5de and the index in 8c6631f9d, and no
record superseded the clauses that required them. At `main` the gate had no check at all, and
109 of the 128 fixture paths the old index named no longer existed.

The relation had drifted while nothing watched it. `supervise` had no elaboration row, so the
elaboration was not total. `[S-SPAWN]` admitted every `Copy` capture, while the checker refuses a
capability that crosses into a task outside `Delegated<C>` (`capability-crossing`), so Core
admitted programs the checker refuses on its main confinement rule. `[S-OVERLAP]` called two
distinct literal indices disjoint, while the checker and spec/05 refuse them.

Separately, three records disagree on where a retained `argued` case lives: ADR-0042 decision 3
puts a paper proof "in the ADR or design note that claims it", [design/formal.md](../design/formal.md)
asks for "a retained review or proof argument", and ADR-0174 keeps retained evidence outside the
tree at an `evidence-*` tag.

## Program

[`crates/wizc/tests/programs/core/a_capability_crosses_into_a_task_only_inside_delegated.wzi`](../../crates/wizc/tests/programs/core/a_capability_crosses_into_a_task_only_inside_delegated.wzi)
is refused three times by the checker and was admitted by the Core rules at `main`;
[`examples/v0.3/capabilities.wzi`](../../examples/v0.3/capabilities.wzi) is the delegation both
admit. [`crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.wzi`](../../crates/wizc/tests/programs/supervise/one_requests_bug_ends_that_request_only.wzi)
ran on both engines with no elaboration row for its `supervise`.

## Decision

The gate ADR-0085 requires is checked by code that reads no document: `crates/wizc/tests/corpus.rs`
maps every variant of `Item`, `ExprKind`, `StmtKind`, `LoopKind`, `PatKind`, `TypeRefKind` and
`ForeignKind`, through one exhaustive `match`, to the Core rule ids that give it meaning, so an AST
variant added without its rules does not compile, and the corpus test fails when a rule id that
match names is exercised by no corpus program; a rule counts as exercised by a `run` program, which
the runner executes on the bytecode VM and the native tier, and a static `S-` rule also by a `check`
or `check-fail` program, which the checker judges (ADR-0085 item 7). `docs/formal/core.md` names,
at the end of each rule, the corpus program that exercises it, or the Rust test when no
single-file program can reach the rule; those names are reviewed at a release and never tested.
`docs/formal/core-index.md` is retired and is not restored. A retained `argued` case for a Core
proposition is law text and lives in `docs/formal/` beside `core.md`, one page per proposition,
cited from the proposition it argues.

## Rejected

- **Restoring `core_law.rs`.** It parsed two Markdown files, which the test rules forbid, and its
  fixture paths rotted the moment the fixtures moved: it held a table of names, not the behaviour
  they named.
- **Restoring the index as a reviewed document.** It would be a second copy of what `core.md` and
  the match already say, and nothing in it would stop an AST variant from shipping with no rule.
- **A Core reference interpreter now.** ADR-0085's revisit clause allows one, and it would let the
  corpus compare against Core itself, but it is a project of its own and the gate needs a check
  today.
- **An `argued` case in the ADR that claims it.** An argument follows the rules it argues and
  changes when they do, while a record's text keeps its meaning (ADR-0174 decision 6).
- **An `argued` case at an evidence tag.** Evidence is a record of a run; an argument is part of
  the law a reader needs at the revision they read.

## Interactions

- **Memory:** none.
- **Effects:** none; no program changes meaning.
- **Authority:** `[S-SPAWN]` and `[S-SUPERVISE]` now state the crossing rule the checker already
  enforced, so T2 and T5 quantify over the relation the checker admits.
- **Concurrency:** none.
- **Tooling:** the corpus runner gains the match and one assertion; the docs-review skill reads the
  fixture names at a release.
- **Native and component boundaries:** none; `S-BINDING` and `S-COMPONENT` are exercised by
  single-file programs that run under simulation.
- **Self-hosting:** a self-hosted compiler's AST needs the same map when it replaces this one.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No program changes
meaning, no pinned project is affected, and no migration epoch is created.

## Acceptance

`every_program_behaves_as_recorded` in `crates/wizc/tests/corpus.rs` ends with an assertion that
names every Core rule the map names and no corpus program exercises; an AST variant missing from
the map is a compile error in that file.

## Rationale

The match is a type-level guard, which the test rules allow ("what must hold of the source is a
lint, a deny or a type"), and it reads no file. Coverage reuses the runner that already executes
both engines, so a rule's evidence is a program that runs, which is what G-120's acceptance asks.
The fixture names in `core.md` stay useful to a reader and cost nothing when they drift, because a
release review reads them. Putting `argued` cases beside `core.md` keeps a proposition and its
argument at one revision, which neither an ADR nor a tag can.

## Revisit if

Rules that only a Rust test can exercise, because they need packages, a second module or a native
library, grow until the coverage assertion no longer says much about them; or a Core reference
interpreter lands and the corpus can compare each program against Core itself.

**Amended 2026-11-16.** The gate is what `crates/wizc/tests/corpus.rs` checks mechanically, and no more. The exhaustive match covers every enum the parser produces, `MemberKind`, `StrPart`, `MatchSource`, `UnOp`, `BinOp`, `Align` and `FmtKind` beside the seven named above, with no wildcard arm, so a variant added to any of them does not compile until it names its rules, and each rule the match names must be written in a passing corpus program. `CORE_RULES` in the same file lists every rule id, so a rule leaves the gate only by a visible change to that list, and the corpus test fails while any id is claimed by no passing program. A program claims the rules it exercises in its opening comment lines (`// rules: R-CANCEL, S-OVERLAP`); a static `S-` rule counts from any mode and every other rule only from a `run` program or project, and a program that claims an unknown id, or a dynamic rule without running, fails. `RUST_TESTED` names the two rules a Rust test reaches instead, `G-EVIDENCE` and `R-DIRTY`, because a native library's callbacks run only in production. A `run` program runs its `test` blocks on the VM only, and `main`, where it has one, on the VM and on the native tier, which falls back to the VM for an operation it does not lower: "executes on the bytecode VM and the native tier" above holds for `main` alone, and the single-file `S-BINDING` and `S-COMPONENT` programs run until their binding call and their `instantiate` are refused. Three things stay reviewed at a release and are not tested: that a claiming program shows its rule's behaviour, that the match names the right rules, and that `CORE_RULES` is the rule set of `docs/formal/core.md`, so a rule added to `core.md` alone goes unseen until that review. The per-rule fixture names move from `core.md` into the claiming programs' headers.

**Amended 2026-11-21 by [ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md).** The rule ids are the typed enum `wizcore::Rule`, which the corpus gate and the reference oracle share, so `CORE_RULES` and the string match left `crates/wizc/tests/corpus.rs` and a rule that does not exist cannot be named there. Coverage also counts what the oracle fires: a program inside the oracle's coverage that claims a dynamic rule the oracle implements fails unless the oracle fired that rule running it, and each rule the oracle implements must fire in some program it runs. "That a claiming program shows its rule's behaviour is reviewed, not tested" now holds only for programs outside the oracle's coverage and for rules it does not implement.

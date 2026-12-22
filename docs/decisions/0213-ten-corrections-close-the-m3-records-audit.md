# ADR-0213: Ten corrections close the M3 records audit

- Status: accepted
- Date: 2026-11-16
- Amends: [ADR-0042](0042-theory-sequencing.md) decision 4 (what enforces decision 3),
  [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)
  decision 6 (how an accepted record changes) and the restore sentence of its Interactions,
  [ADR-0192](0192-package-integrity-is-identity-signature-and-drill.md) (its Acceptance is restored,
  with a dated note), [ADR-0205](0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md) in who
  adds a dependency's `uses ambient`,
  [ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) in items
  12, 14 and 15, [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) in two more sentences
  ADR-0206 changes and in its exit criterion,
  [ADR-0207](0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md) in how it files the
  bootstrap hop and its item 5,
  [ADR-0210](0210-neither-borrowing-across-helper-calls-nor-closure-set-dispatch-joins-the-pass-set.md)
  in where its evidence is retained, [spec chapter 11](../spec/11-concurrency.md#crossing-between-tasks)
  in how a `Copy` and `Transfer` value that is not `Data` crosses,
  [spec chapter 13](../spec/13-effects.md) in what a clause's order is checked by, G-114's acceptance
  in [ROADMAP.md](../../ROADMAP.md), and the G-023 and algorithm-corpus boxes of
  [Gate 1](../launch/readiness.md#gate-1-foundation-and-bootstrap-baseline)
- Extends: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (the bootstrap hop
  ADR-0207 states)
- Amended by: [ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md) in item 1, [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md) in item 8, and by the note of 2026-12-22 in the table under Acceptance

## Problem

The M3 audit of the records, read again by a second auditor on 2026-11-16, confirmed thirteen
findings and narrowed eight. Two of the law corrections it led to have their own records:
[ADR-0211](0211-a-function-type-with-no-uses-holds-no-capability.md) (a function type with no
`uses` holds no capability) and
[ADR-0212](0212-a-restricted-launch-names-every-native-binding-it-runs.md) (a restricted launch
names every native binding it runs). The fix-tool and Core-gate repairs are amendment notes of
2026-11-16 on ADR-0204 and ADR-0205. Ten more change or reinterpret law and had no record. Two
Gate 1 boxes stood on evidence that left the tree or on text a commit rewrote. Many records'
Acceptance names a test the cut of 2026-11-14 deleted. Four accepted records were rewritten in
place, against ADR-0174 decision 6, and ADR-0174 itself states a restore step whose script is gone.
A `uses` clause's order is required by the spec and checked by nothing. ADR-0206 changes two
sentences of ADR-0131 it does not declare and leaves a graph with linear link payloads no way to
remove a node. ADR-0207 adds a rule to the bootstrap chain under "Reaffirms". ADR-0205 tells a
dependency's owner to fix a diagnostic that owner never sees. ADR-0210 retains its evidence
nowhere a reader can find it.

## Program

The Gate 1 box "Independent semantic-preservation checks cover every active lowering boundary
under the pass contracts G-023 names: G-023 is held" is ticked, and the small-step Core reference
and the oracle tests G-023 was held on are not in the tree.

A graph whose links are resources, under ADR-0206 as accepted:

```wzi no-parse
resource Lamp {
    name: String
}

fn close(lamp: Lamp) uses io {
    match lamp {
        Lamp(name: name) => print("closed {name}")
    }
}

fn rewire() uses io {
    var g = Graph<String, Lamp>()
    let a = g.add_node("a")
    let b = g.add_node("b")
    let _ = g.connect(a, b, Lamp(name: "a to b"))
    if let Some(lamp) = g.disconnect(g.outgoing(a)[0]) {
        close(lamp)
    }
    let _ = g.remove_node(a)   // refused: `remove_node` requires `E: Copy`, disconnected or not
}
```

[`fixits/ambient_in_a_dependency/`](../../crates/wizc/tests/programs/fixits/ambient_in_a_dependency/)
withholds the dependency's `uses ambient` fix from the importer, and `wzi check` in the dependency
itself reports nothing.

## Decision

**Each correction below is law from this date. Each decision record it changes names this record
in a header line, and carries a dated note pointing here where its text changes.**

1. **G-023's box is held at `80cf76c` and read narrower at the candidate.** G-023 asks for
   metamorphic tests, a small-step Core reference, per-pass WIR invariants and translation
   validation for native regions, and is held at `80cf76c` on the oracle tests the merge tier ran
   there ([declaration](../declarations/m1.md)). The Core reference and the oracle tests left the
   tree on 2026-11-14 under the owner's test policy. At the candidate the independent checks are
   the WIR-M verifier, which checks every compiled program's structure, initialization, ownership
   and borrows before and after the ownership pass; the corpus, whose `run` programs' `main` runs on
   the VM and the native tier against the recorded output; the generated differential and
   metamorphic samples the workspace tests run; and the `backend_differential` fuzz target in the
   nightly cycle. None of them is a Core reference or a translation check of a native region, so
   this is narrower than G-023's acceptance. The box stays ticked with this reading written beside
   it, and the Gate 1 record lists it for the owner.
2. **The algorithm-corpus box reads as commit 6860fd489 wrote it.** The LeetCode suite was reduced
   to 130 pinned problems at the owner's direction, and that commit rewrote the box and the G-110
   prose in the roadmap without a record. This record adopts the new text: the corpus checks the
   130 problems and runs each Wizzy driver against its pin, and the comparison suite gives equal
   output in Python, Go and Rust. A WZAUDIT catalogue disposition, reviewed solutions, resolved
   findings and source-bound results are no longer Gate 1 items; the M1 qualification behind G-056
   stays at its evidence tag.
3. **An Acceptance that names a retired test is historical.** A test deleted on 2026-11-14, cited
   at an evidence tag or as "retired", says what held at that revision and is not evidence at a
   later candidate, which is ADR-0205's reason for not retargeting its own gates. Where a corpus
   program, a surviving test, a lint or a type exercises the decision today, the table under
   Acceptance names it, and the milestone's gate record cites that. Where nothing does, the
   decision is kept by review: at each milestone the docs review of AGENTS.md "Docs" reads it
   against the code, and the gate record lists it as a known limitation. That covers the process
   and records laws (ADR-0144, 0148, 0149, 0150, 0155, 0162, 0166, 0167, 0173, 0174 and 0176) and
   the decisions the table marks as review. ADR-0042 decision 4, "a test enforces decision 3", is
   replaced the same way: decision 3 is read at that review, which checks that every guarantee
   names its evidence class ([docs/writing.md](../writing.md#what-review-decides)). Review is weaker
   than a test. It runs once a milestone, a regression can live between two reviews, and nothing
   fails when a review misses one. The owner chose it on 2026-11-14 because the suite had grown to
   restate the implementation and bind prose to code, and those tests slowed every change more than
   they protected a user; AGENTS.md "Tests" keeps a test only where it pins a contract a user can
   hit or a fixed real bug.
4. **An accepted record changes only by a retargeted link, a header line and a dated note.**
   Beyond ADR-0174 decision 6's link to a removed path, changed to the tag by path alone, an
   accepted record changes only by a header line naming the record that amends it and a dated
   amendment note at its end that points at that record. No sentence is rewritten in place.
   ADR-0192's Acceptance, rewritten in afe961a43, is restored to its accepted words, and the
   retirement of its `hashlib` cross-check is a dated note. The words "(retired on 2026-11-14; no
   tag holds it)" that the same commit added to ADR-0193, ADR-0195 and ADR-0197 change no guarantee
   and stay; a later fact of that kind goes in a dated note.
5. **Nothing restores evidence.** `scripts/restore_evidence.py` left the tree on 2026-11-15 in
   6860fd489. ADR-0174's "CI and the merge tier restore first and fail if the tag cannot be
   fetched", and the skip on a machine without the data, describe nothing that exists: no CI step,
   tier or test restores or reads retained evidence, and a reader reaches it by its link at the tag.
6. **A `uses` clause's order is the formatter's.** The checker compares a clause with the set it
   names, which has no order: it requires the roll-up (`uncanonical-effects`) and the set the body
   needs. `wzi fmt` sorts a clause, and the corpus holds every program to canonical format, so a
   public clause written `uses io, fs` checks, and `wzi fmt` writes it `uses fs, io`. A function
   type's row keeps its one spelling, which the checker compares as written.
7. **Graph domains.** ADR-0206 declares two more ADR-0131 sentences it changes: the Acceptance's
   "a persistence round-trip that remaps handles explicitly", which becomes G-096's "a persistence
   round trip preserves coordinates, and merging a loaded domain into a live one remaps handles
   explicitly", and the `Graph` bullet's "typed node and edge handles, adjacency in both directions,
   and traversal that does not recurse on the host stack": the handles are typed, adjacency runs
   both ways (`outgoing`, `incoming`), every operation is iterative, and traversal is user code over
   a `List` or a `Deque` (ADR-0178 item 5), so no traversal helper exists.
   `g.remove_node(n) -> (N, List<E>)?` removes `n` and every incident link and moves their payloads
   out, the links in ascending link-slot order, for every `E`, and answers `None` for a stale node;
   the `E: Copy` bound goes, as `a.remove(h) -> T?` moves its payload out under ADR-0082. A value
   that is `Copy` and `Transfer` and not `Data`, a `Secret` or anything holding one, `Arena<Secret>`
   included, crosses a task boundary by copy. Chapter 11 named only the `Data` copy and the resource
   move, and ADR-0206 item 12 restated that gap; chapter 10 already writes `<T: Transfer>` for
   generic code that crosses tasks and keeps its value, and this record closes the gap in chapter
   11. ADR-0206 item 12's first bullet reads: copied when `Copy`, moved when linear.
8. **The bootstrap hop extends ADR-0127.** Once the compiler adopts a feature the frozen seed
   lacks, the chain gains a hop: the seed builds the last compiler written without the feature, and
   that compiler builds the next. The seed is never refrozen to add a feature. ADR-0207 files this
   as an extension of ADR-0127, and G-114's acceptance gains: every hop compiler between the seed
   and the compiler of record is retained and rebuildable from the seed. ADR-0207 item 5 amends
   ADR-0131's exit criterion instead of reading it: "no user invents untyped integer ids to preserve
   the RC theorem" is not judged at M4. The M4 compiler's typed id structs are the DIY route
   ADR-0131's Program describes, with the untyped defect removed and, for removable stores, slot
   reuse removed; the criterion is judged at G-096, against programs that have `Arena` to choose.
   ADR-0131's reason for fixing the design at M3 is met in part: the M4 compiler is written against
   its laws, and its API is first used by the M6 migration of ADR-0207 item 4.
9. **A dependency's `uses ambient` is added by hand.** ADR-0194 checks ambient authority at a
   public function of a non-root package, so the dependency's owner, checking that package as the
   root, sees no `ambient-across-boundary`, and `wzi fix` in an importer withholds the fix
   (ADR-0205). ADR-0205's "The owner fixes the dependency in that package" means the owner writes
   `uses ambient` by hand, from the withheld report an importer's `wzi fix` prints; no tool applies
   that fix.
10. **ADR-0210's evidence is at the M3 evidence tag.** Its classifier census, both experiments'
    logs and the prototype commits are retained at the M3 evidence tag named in
    `docs/declarations/m3.md`. Its population adds two parts to the criteria's corpus of
    2026-09-07, the backend artifact store and the twelve runtime benchmarks, and the 130 LeetCode
    drivers stand where the reviewed audit programs stood; both are part of its dated reading.

## Rejected

- **Unticking G-023's box until a Core reference returns.** G-023 is held by a declaration at
  `80cf76c`, and an unticked box would say the row is not held. A named reading keeps both facts
  visible: what held then, and the narrower check that holds now.
- **Restoring the retired tests a record names.** They were cut on purpose, and most restate the
  implementation or bind prose to code, which AGENTS.md forbids. Retargeting each to a tag and
  calling it evidence would be the move ADR-0205 rejects.
- **Allowing inline "(retired on DATE; no tag holds it)" annotations in ADR-0174 decision 6.** That
  makes two ways to change a record's text, and a reader of the sentence could not tell an
  accepted word from a later one. The three existing annotations are true and are kept as written.
- **`remove_node` keeping `-> N?` and panicking for a linear `E` with a link left.** It turns a fact
  the types know into a runtime failure, and it differs from `a.remove(h)`, which moves the payload
  out.
- **Leaving the bootstrap hop to G-114's record.** ADR-0207 already relies on the hop to choose its
  route, so leaving it unrecorded would make an M3 decision rest on a rule that does not exist yet.
- **A checker refusal for an unsorted `uses` clause.** It refuses programs that check today, for an
  order the formatter already writes.

## Interactions

- **Memory:** `remove_node` moves link payloads out instead of abandoning them; no runtime exists
  for it before G-096.
- **Effects:** a clause's order is never a diagnostic; its set and its roll-up are checked as before.
- **Authority:** none. A dependency's ambient boundary is unchanged; only who writes its fix is
  stated.
- **Concurrency:** a `Secret` crosses by copy, the rule chapter 10 and
  [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md)'s `Transfer` already imply; no
  corpus program sends one to a task.
- **Tooling:** `wzi fix` is unchanged. The docs review at each milestone takes on the decisions item
  3 leaves without a test.
- **Native and component boundaries:** none.
- **Self-hosting:** G-114's seed retains each hop compiler.
- **Records:** G-026's box keeps its tick on [ADR-0200](0200-the-integrator-declares-m2-on-what-a-tier-runs.md)'s
  retirement of Miri, which needs no new record; the box names that reading.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No shipped program
changes meaning: the checker never compared a clause's order, the crossing of a `Secret` is stated
as chapter 10 already implies it, and graph domains are unbuilt until G-096 at M6. There is no
migration epoch.

## Acceptance

- Items 1 and 2: the two boxes of Gate 1 carry these readings, and the Gate 1 record cites, at the
  candidate, `cargo test -p wizc` (the corpus, `differential.rs` and `metamorphic.rs`), the nightly
  fuzz manifest that includes `backend_differential`, and one `evals/leetcode/compare.py` run.
- Item 3: today's evidence for the decisions the M3 audit found resting on retired tests.

  | Record | What exercises it today |
  | --- | --- |
  | ADR-0169 (an `inout` function slot has a fixed row) | `core/an_inout_function_slot_keeps_its_row.wzi` and `refusals/an_inout_function_slot_holds_only_its_row.wzi` for the slot; `a_scoped_grant_refuses_every_ambient_path_to_its_effect` and `callbacks_cannot_launder_authority_past_the_launch_filter` in `crates/wizc/tests/capability_threats.rs` for what a constant and a default carry to the launch; a constant callable in cleanup, a conversion or a task: review |
  | ADR-0195 and ADR-0197 (a wrapper cannot shrink evidence; the dirty entry) | `run_and_test_load_the_locked_libraries_and_the_locked_plugin` in `crates/wzi/tests/package_interop.rs`, through a root helper and through a callable stored in a constant and reached by a closure passed to a generic function; the constant and default fixtures of `callbacks_cannot_launder_authority_past_the_launch_filter`; `enter_dirty`'s refusal of a suspending callable: review |
  | ADR-0194 (a restricted launch refuses a dependency's `uses ambient`) | the `--deny-all` launch in `run_and_test_load_the_locked_libraries_and_the_locked_plugin` |
  | ADR-0187 (the scoped grant grammar) | `a_target_beyond_the_grammar_is_refused_before_execution` in `capability_threats.rs`; the rest of the grammar: review |
  | ADR-0177 (a limit answers alike on open, edit and cold) | `declared_limits_refuse_exactly_and_deterministically_on_generated_programs` in `crates/wizc/tests/differential.rs` for a cold check; open and edit: review |
  | ADR-0168 (a value whose linear parts moved may be replaced) | review |
  | ADR-0140 (teardown keeps the per-turn bound) | review: no test reads `unbudgeted_drained` or `max_deferred_batch` |
  | ADR-0193 (`mislabelled-version`) | review |
  | ADR-0042, ADR-0130 and ADR-0190 (documents bound by tests) | review, under AGENTS.md "Docs" |
  | ADR-0144, 0148, 0149, 0150, 0155, 0162, 0166, 0167, 0173, 0174 and 0176 (process and records) | review |

  Any other record whose Acceptance names a retired test is read at the same review, and its
  current evidence, or "review", goes in the milestone's gate record.
- Items 4 and 5: ADR-0192's Acceptance reads as accepted, with the note of this date; ADR-0174
  carries the note of this date.
- Item 6: [spec chapter 13](../spec/13-effects.md) states it, and the corpus's canonical-format
  check holds every program's clauses sorted.
- Item 7: research gate G-096 at M6, whose scenarios gain the removal of a node from a graph with
  linear link payloads; chapter 11 states the crossing.
- Item 8: G-114's row in [ROADMAP.md](../../ROADMAP.md) and G-113's retained chain.
- Item 9: [`fixits/ambient_in_a_dependency/withheld.stderr`](../../crates/wizc/tests/programs/fixits/ambient_in_a_dependency/withheld.stderr)
  is that fix's fixture.
- Item 10: the M3 declaration page names the tag.

## Rationale

Each correction states what the tree already does or what an accepted record already needed, in
the smallest form that leaves no sentence false. Where a guarantee lost its test, the record says
so and names the review that keeps it, rather than citing an old revision as if it were current
evidence. Changing records only by header lines and dated notes keeps every accepted word
readable as it was accepted, which is what ADR-0174 decision 6 was for.

## Revisit if

A decision this record leaves to review regresses unnoticed between two milestones and a user meets
it, which is evidence that the decision needs a test again; or a Core reference returns, which lets
G-023's box read as G-023 was held.

**Amended 2026-11-21 by [ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md).** A small-step Core reference compares the corpus again: `crates/wizcore` runs Core's rules and the corpus runner requires the VM's output from every program inside its coverage. Item 1's reading widens by the fragment the oracle covers, the sequential and cleanup rules (23 of the 265 corpus `run` programs on this date); native regions stay checked by the VM-versus-native differential and the engine-settings sweep, and the reading widens further as the oracle's coverage does.

**Amended 2026-11-22 by [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md).** Item 8's hop is also forced by a change to the image format version or to the native helper ABI, and each hop records the substrate revision it links. G-114's acceptance further gains that the compiler of record rebuilt from the seed on a clean machine is byte-identical to the retained one.

**Amended 2026-12-19 by [ADR-0239](0239-seven-corrections-close-the-gate-1-audit.md).** The fuzz manifest the Acceptance cites is the night's, over the targets in `fuzz/` at the candidate; `backend_differential` left the tree on 2026-12-12.

**Amended 2026-12-22.** In the table under Acceptance these replace "review". Sessions are in
[`frontends.json`](../../compiler/frontends.json).

- ADR-0193: `a_mislabelled_version_is_refused_at_publish` in `crates/wzi/tests/packages.rs`, and the
  sessions "publish refuses a version smaller than the interface difference from a yanked release" and
  "interface diff serve" (its `versionCheck` requests).
- ADR-0187: `a_target_beyond_the_grammar_is_refused_before_execution`,
  `a_scoped_grant_bounds_what_the_root_can_narrow` and
  `a_scoped_grant_refuses_every_ambient_path_to_its_effect` in `capability_threats.rs`, and
  `an_audit_records_each_admission_with_its_enforcer_and_matches_the_manifest` in
  `crates/wzi/tests/cli.rs`. The rest of the grammar, a union of two grants, `--audit` on `test` and
  `repl`, and that no launch path reads standard input stay review.
- ADR-0177, open and edit: the sessions "a refused edit keeps the last checked source", "serve answers
  from the last checked source after a work stop" and "lsp keeps the last checked document after a work
  stop", which hold the two compilers to one answer and write none down.
- ADR-0168, the accepted case: [`a_moved_out_resource_binding_takes_a_new_value.wzi`](../../crates/wizc/tests/programs/core/a_moved_out_resource_binding_takes_a_new_value.wzi),
  and [`a_live_resource_is_not_overwritten.wzi`](../../crates/wizc/tests/programs/refusals/a_live_resource_is_not_overwritten.wzi) for a
  live whole value. A panic while the replacement is built, a nested or tuple target and a live sibling
  stay review.
- ADR-0195, the static refusal: `a_foreign_callback_must_finish_without_parking` in
  `crates/wizc/tests/corpus/frontend.rs`, `a_named_twin_refuses_a_callback_that_parks` in
  `corpus/bootstrap.rs`, and
  [`a_callback_held_in_a_local_is_refused_where_it_is_handed_over.wzi`](../../crates/wizc/tests/programs/refusals/a_callback_held_in_a_local_is_refused_where_it_is_handed_over.wzi).
  The run-time refusal stays review.
- ADR-0167 is superseded from M3 on by
  [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md),
  and ADR-0173 by [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md)'s note of
  2026-12-07; neither is read at the review as law in force.

# Audit handoff, 2026-09-03

> **Archived 2026-09-06.** A closed audit, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

An adversarial read of the 38 commits between `f1a55d1` and `fb36252` (the two days ending
2026-09-03), against [AGENTS.md](../../../AGENTS.md) and [CONTRIBUTING.md](../../../CONTRIBUTING.md).
What the audit repaired is in the commit that carries this file; git records it. This
file holds what the audit found and did not settle, because each item needs a decision or
more work than a repair.

Nothing here is normative. Where an item touches an accepted record, the record governs
until a superseding one cites the evidence below.

## Design questions

- **ADR-0120 changes ADR-0092's tier model without saying so.**
  [ADR-0120](../../decisions/0120-shadowing-yields-a-call-it-cannot-take.md) lists three
  receiver tiers: this module; the receiver type's home module *together with the
  prelude's Wizzy functions*; the prelude's builtins. `receiver_candidate_tiers` in
  `crates/wizc/src/check/world.rs` matches that.
  [ADR-0092](../../decisions/0092-dot-calls-reach-the-type-s-home-module.md) says the prelude
  stays in the fallback set *behind* the home module and never distinguishes a prelude
  function written in Wizzy from one written in Rust. Two consequences are unrecorded: a
  home-module `show(p: Point)` and the prelude's generic `show<T: Show>` now sit at the
  same distance, which is the case the "never two fitting candidates at the same
  distance" invariant depends on excluding; and whether a prelude function is Wizzy or
  Rust becomes language-visible, which AGENTS.md's representation rule forbids. Decide:
  either the prelude is one tier behind the home module and the code follows, or
  ADR-0120 states why sharing the distance cannot produce two fitting candidates and why
  builtins are a separate tier, and marks ADR-0092's fallback sentence amended.
- **ADR-0119's law is wider than its tests.**
  [ADR-0119](../../decisions/0119-a-rejected-import-is-a-mark.md) says every compiler query,
  including hover, completion, definition, `wzi effects` and `wzi capabilities`, answers
  for a rejected import exactly as it would with the fix-it applied. The only test,
  `a_rejected_import_answers_and_binds_nothing` in `crates/wizc/tests/imports.rs`, asserts
  diagnostic codes and the collision case. Either add the query and manifest tests or
  narrow the record to what is held.
- **ADR-0121 names a better design and no phase.** Its Rationale says making `Ty` a DAG
  with interning is "the better end state" and that the residual is recorded "until
  then". AGENTS.md requires naming the phase that delivers it, and
  [ROADMAP.md](../../../ROADMAP.md) has no interning item. Add the roadmap line and cite it.

## Records that do not follow the template

- None of [ADR-0118](../../decisions/0118-unreleased-migrations-close-with-their-spelling.md)
  through [ADR-0124](../../decisions/0124-source-is-what-it-renders.md) has a one-paragraph
  Decision. ADR-0118 also bundles two reaffirmations (of ADR-0052 and ADR-0065) into a
  record about migrations, and ADR-0122 carries a Consequences section the template does
  not have. Restructure: one bold paragraph under Decision, mechanism under Rationale,
  the reaffirmations as Revisit-if entries on the records they reaffirm.
- ADR-0123 carries a dated correction note for a bullet that was rewritten in the same
  commit. Keep one: either the original bullet struck through under the note, or the
  corrected bullet alone with git holding the history.

## Duplicated facts without a drift test

CONTRIBUTING's rule is that a fact with a canonical source is staged, generated, or bound
by a test, never restated. These are restated:

- **The 2026-09-02 memory gate record** (`benchmarks/memory/RESULTS.md` is canonical) is
  repeated with numbers, date, commit, and toolchains in `README.md`, `ROADMAP.md` (twice),
  `STATUS.md`, `site/src/pages/index.astro`, `docs/launch/claims.md`, and
  `docs/launch/earned-media.md`. The fix is a generated `site/src/generated/memory-gate.json`
  emitted by `stage-docs.mjs` from the newest `gate-*.json`, read by the homepage card,
  with the prose copies reduced to a link and STATUS keeping the ratio range.
- **README's Status section** is still 113 lines of current-status claims after
  `STATUS.md` was made the single home. Keep the opening paragraph and move the bullets.
- **STATUS.md and ROADMAP.md** restate each other on the self-hosting gate, the Wasm
  compile-target boundary, and the deferred-drop repair. ROADMAP keeps the gate and the
  mechanism; STATUS keeps what holds today.
- **STATUS.md lists all CLI commands by hand.** The site's CLI page is pinned to
  `wzi --help` by `crates/wzi/tests/cli.rs`; STATUS is not. Replace the cell with a link.
- **The root capability** is described at length in `site/src/content/docs/learn/tour.mdx`,
  `guides/files-and-environment.mdx`, and `site/src/pages/index.astro` as well as the
  reference page. Each should carry one sentence and the ADR link.
- `site/src/content/docs/community/index.md`, `site/src/pages/index.astro`, and
  `STATUS.md` say the repository is private. They are now on the visibility checklist in
  [readiness.md](../../launch/readiness.md); a test that fails on the phrase once a
  `repositoryPublic` constant flips would be stronger.

## Smaller items

- `benchmarks/memory/gate-2026-09-02.json` added `unbudgeted_drained` to every counter
  block without a schema bump; `run.ps1` still writes `schema = 3` and
  `benchmarks/memory/README.md` calls schema 3 a fixed contract. Bump to 4, or state that
  counter sets may grow within a schema.
- `benchmarks/memory/RESULTS.md` names what teardown pays for `green_fanout` and
  `deep_drop` but not `alloc_churn`, which retires 343,976 of its 409,000 drained values
  there.
- `crates/wzi/tests/launch.rs` duplicates the `wzi` and `out` helpers from `cli.rs`.
  Folding its seven tests into `cli.rs` is mechanical.
- `crates/wizc/tests/memory.rs` asserts `unbudgeted_drained > 0`, which holds only for the
  current scheduler quantum and workload sizes; `deferred_turns > 1` is the property.
  The budget `256` is also hardcoded there while `DEFERRED_DROP_BUDGET` is private to
  `crates/wizc/src/vm/exec.rs`.
- `the_published_cli_reference_lists_exactly_the_commands_that_exist` compares command
  order as well as names, which its name does not claim.
- `docs/launch/adoption.md` generalizes ("every surviving solo language", "every healthy
  small language") and cites survey figures without links. Attach sources or scope the
  claims to the projects studied.
- Hidden characters: [ADR-0124](../../decisions/0124-source-is-what-it-renders.md)'s set
  now includes the soft hyphen. The line and paragraph separators `U+2028` and `U+2029`
  and the Hangul fillers `U+115F`, `U+1160`, `U+3164`, `U+FFA0` render as blank or as a
  break depending on the viewer and are not in the set. Decide whether "renders as
  nothing" covers them.
- `docs/research/archive/recovery-ledger-2026-08-29.md` keeps per-item "answered by" markers
  that stopped being maintained; the header now says so. Bringing Q07, Q12, Q19, and Q20
  current (ADR-0091, ADR-0118, the prelude inventory, ADR-0094) would let the sentence go.
- The em-dash test in `site/scripts/site.test.mjs` exempts `docs/decisions` and
  `docs/research` wholesale. A date cutoff would hold new records to the rule while
  leaving the old ones as written.

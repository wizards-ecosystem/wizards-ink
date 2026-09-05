# Study: Exact Private `uses` Clauses Against Boundary-Explicit Effects

Date: 2026-09-04 · Status: **nonnormative** evidence report · Governing law:
[ADR-0008](../decisions/0008-effects-dial-3.md), [ADR-0034](../decisions/0034-effect-versioning.md),
[ADR-0038](../decisions/0038-signature-disclosure.md),
[ADR-0080](../decisions/0080-uses-projects-nominal-captures.md), [spec/13](../spec/13-effects.md)

Starting point: commit `a59bd4ebfa01e4f6446ee7856a44503b288f26ef` on `main`, clean worktree.
Every measurement below was taken with the `wzi` binary built from that commit, plus one
temporary switch in the effect checker that was removed before this document was written
(§7).

## 1. The question

Two designs were compared.

**A, the current design.** Every effectful function writes a compiler-maintained `uses`
clause. A private clause equals the inferred authority projection exactly. A `pub` clause
is a canonical authority ceiling and may reserve headroom. A bare private signature is a
promise of authority freedom.

**B, boundary-explicit.** The compiler still infers a full capture summary for every
function, but an ordinary private helper writes no clause. Clauses remain on `main`,
`pub fn`, interface requirements, stored or returned function types, native and component
boundaries, package and build-plugin entry points, compiler-invoked lifecycle hooks such as
resource `close`, and any private function whose author wants a contract. A bare private
signature means "infer this", not "this is authority-free".

The two designs share one inference engine and one runtime authority policy. They differ
only in what source must say, what the checker reports, what `wzi fix` writes, and what a
reader can learn from a diff. Nothing here proposes changing launch attenuation, manifests,
or the capture summary.

## 2. What the current implementation actually does

Read before measuring: `crates/wizc/src/check/effect_check.rs`, `crates/wizc/src/api.rs`,
`crates/wizc/src/authority.rs`, `crates/wizc/src/docgen.rs`, `crates/wzi/src/main.rs`, and
`crates/wizc/tests/effects.rs`. Each assumption in the brief was checked against code and
against a running binary.

| Assumption | Holds? | Evidence |
| --- | --- | --- |
| Inference is independent of written clauses | Yes | `effect_check::check` runs the worklist fixpoint over every body, then `verify_clauses` compares afterwards. The fixpoint never reads `declared_effects`. |
| Manifests and launch authority use inferred effects | Yes | `authority::manifest` and `authority::required` read `checked.effects.fns[..].ground`; a wrong clause does not change them (`a_wrong_clause_does_not_stop_the_manifest`). |
| Behavior facets and authority stay separate | Yes | `FnEffects` carries `ground`, `origins`, `params`, `cleanup_params`, `facets`, `unknown`; `uses` projects `ground` only. |
| Provenance and origins are retained | Yes | `CaptureOrigin { effect, provenance }` survives to `wzi effects --json` and the doc renderer; a captured closure re-labels its origins `captured`. |
| Callbacks, closures, recursion, cleanup propagate | Yes | Cases 4 to 7 below; each reached `main` with no clause on any private caller along the path. |
| Public ceilings stay distinct from inferred use | Yes | `FnEffects` rows report `effects`, `declared`, and `reserved` separately; `later — authority-free (reserves io)`. |
| Unknown or incomplete code is represented conservatively | **Partly** | The summary sets `unknown` and propagates it. Three human surfaces ignored the bit: `wzi effects` printed `authority-free` for a function whose body is `???`, `wzi doc` rendered "inferred authority: none", and `wzi capabilities` reported a clean manifest with exit 0 because a hole is a warning and `unsoundness` only consulted error diagnostics. Fixed in this pass (§8). |

Two facts about the query surface matter for design B and were not in the brief:

- `hover`, `symbols`, and `allowed_effects` render `FnInfo::declared_effects`, the written
  clause, not the inferred summary. Under A that is sound for private functions because the
  checker forces the two to agree, and correct for `pub` functions because the ceiling is
  the contract a caller sees.
- `fits` ranks hole candidates by `symbol.effects`, again the written clause, against the
  enclosing function's `allowed_effects`.

## 3. Corpus measurements

Compiler fixtures were kept out of these counts. The corpus is the accepted examples
(`examples/v0.1`, `v0.2`, `v0.3`, `site`: 24 files) and the self-hosting rehearsal
(`generated/selfhost/src`: 9 modules).

| Measure | Examples | Rehearsal | Total |
| --- | --- | --- | --- |
| Functions | 71 | 151 | 222 |
| `pub fn` | 0 | 22 | 22 |
| `uses` clauses | 34 | 1 | 35 |
| Clauses on `main` | 23 | 1 | 24 |
| Clauses on `pub fn` | 0 | 0 | 0 |
| Private non-`main` clauses | 11 | 0 | 11 |
| Private clauses design B omits (the two `close` hooks keep theirs) | 9 | 0 | 9 |
| Private effectful functions | 11 | 0 | 11 |
| Private clauses that are the singleton `uses io` | 7 | 0 | 7 |
| Singleton `uses io` clauses design B omits | 5 | 0 | 5 |
| Standalone `uses` lines | 0 | 0 | 0 |
| Source lines removed under B | 0 | 0 | 0 |
| Characters removed under B | 89 | 0 | 89 |

Every clause in the corpus sits on the signature line, so design B removes no line from any
accepted program. The 11 private clauses live in five files; nine of them are ordinary helpers and two are resource `close` hooks, which B keeps as compiler-invoked lifecycle boundaries. They sit in: `v0.2/resources.wzi` (5, all
`uses io`, all inherited from a `close` that prints), `v0.2/effects.wzi` (2),
`site/resources.wzi` (2, same shape as v0.2), `v0.1/read_file.wzi` (1), and
`site/authority.wzi` (1). The rehearsal, the only compiler-shaped Wizzy program, writes one
clause in 2,298 lines: `fn main() uses io`. Its 150 other functions are authority-free and
would look identical under either design.

Documentation samples were counted separately: 11 private non-`main` clauses across
`docs/spec`, `docs/design`, and `README.md`, several of them deliberately illustrating the
rule they would lose under B (`fn record(l: inout Ledger, amount: Int) uses io` in
spec/12, whose clause is the unwind path).

### Signatures rewritten when one helper changes, on the real examples

Measured by editing one body and running `wzi fix` under A; under B the B-style source
(private clauses stripped) was checked with the prototype switch.

| Change | A: signatures `wzi fix` rewrites | B |
| --- | --- | --- |
| `resources.wzi`: `close` stops printing | 5 (`close`, `record`, `total`, `combine`, `handoff`) | 1 (`close`, whose clause is a lifecycle boundary) |
| `effects.wzi`: `cached` stops reading the filesystem | 2 (`cached`, `main`) | 1 (`main`) |
| `read_file.wzi`: `load_names` stops reading | 2 (`load_names`, `main`) | 1 (`main`) |
| `effects.wzi`: `retry` gains a `print` (main already permits `io`) | 1 (`retry`) | 0 |
| `resources.wzi`: `open` gains a `print` (main already permits `io`) | 1 (`open`) | 0 |

The worst case in the corpus is five signatures, all one line each, all applied by one
`wzi fix` transaction, all reviewable as "these five functions no longer print".

## 4. Side-by-side source

`examples/v0.2/resources.wzi`, the file design B changes most. Left is accepted source;
right is what B would accept. Bodies are unchanged and omitted.

```text
// Design A (accepted)                                  // Design B
fn close(l: Ledger) uses io { ... }                     fn close(l: Ledger) uses io { ... }
fn open(name: String) -> Result<Ledger, String> { ... }  fn open(name: String) -> Result<Ledger, String> { ... }
fn record(l: inout Ledger, amount: Int) uses io { ... }  fn record(l: inout Ledger, amount: Int) { ... }
fn total(l: inout Ledger) -> Int uses io { ... }         fn total(l: inout Ledger) -> Int { ... }
fn combine(first: String, second: String)               fn combine(first: String, second: String)
    -> Result<Int, String> uses io { ... }                   -> Result<Int, String> { ... }
fn handoff(name: String)                                fn handoff(name: String)
    -> Result<String, String> uses io { ... }                -> Result<String, String> { ... }
fn main() uses io { ... }                               fn main() uses io { ... }
```

Under A, `record` and `total` say `uses io` although neither body calls anything that
prints: the effect is the unwind path, which closes the borrowed `Ledger`, and closing
prints. The example's own comment calls the clause "a design test for the rule". Under B
`close` keeps its clause, because the compiler invokes it, but the four functions that
inherit the effect say nothing about it; `open` and `record` are indistinguishable at the
signature, though one can print and the other cannot. `examples/site/resources.wzi` has
the same shape: `close` keeps `uses io`, `record` loses it.

`examples/v0.1/read_file.wzi` and `examples/site/authority.wzi` lose one clause each
(`uses fs.read` on the helper); `main` keeps `uses fs.read, io` in both. `word_count.wzi`
is unchanged: its only helper is authority-free. `examples/v0.2/effects.wzi` loses
`cached ... uses fs.read` and `retry ... uses time`, keeping `main`. The rehearsal's
`main.wzi` and `pipeline.wzi` are unchanged: `pipeline`'s two functions are `pub` and
authority-free, so neither design writes anything on them.

## 5. Effect-change experiments

Ten programs, each with a base and a changed version, run through `wzi check --json`,
`wzi fix --check`, `wzi fix`, `wzi effects`, `wzi capabilities`, `wzi run --deny-all`, and
`wzi run --allow ...` under both designs. B was the prototype switch of §7. Diagnostic
counts are for the changed version.

| # | Change | A diagnostics | A `wzi fix` edits | B diagnostics | B edits | Visible in source under B? |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | Deep helper gains `fs.read`; `main` permits only `io` | 3 `missing-effect` (`helper`, `mid`, `main`) | 3 | 1 (`main`) | 1 | Yes, at `main` only |
| 2 | Deep helper gains `io`; `main` already permits `io` | 2 (`helper`, `mid`) | 2 | 0 | 0 | **No** |
| 3 | Helper shared by two `pub fn`s gains `io`; one ceiling lacks it | 2 (`common`, `quiet`) | 2 | 1 (`quiet`, at its ceiling) | 1 | At `quiet` only |
| 4 | Effect arrives through a callback passed to `apply(f)` | 1 (`work`) | 1 | 0 | 0 | **No** |
| 5 | Effect arrives through a local closure | 1 (`work`) | 1 | 0 | 0 | **No** |
| 6 | Effect arrives through mutual recursion (`odd` prints) | 2 (`even`, `odd`) | 2 | 0 | 0 | **No** |
| 7 | Effect arises only through cleanup: `close` starts printing, `touch(h: inout Handle)` inherits it on its unwind path | 2 (`close`, `touch`) | 2 | 1 (`close`, at its lifecycle boundary) | 1 | At `close` only; `touch` shows nothing |
| 8 | A hole makes the summary incomplete | 0 (`hole` warning) | 0 | 0 | 0 | Neither design; see §8 |
| 9 | A `pub fn` starts exercising authority it had reserved | 0 | 0 | 0 | 0 | Neither design; only `wzi effects` (`reserves io` disappears) |
| 10a | Private clause spelled `uses fs.read, fs.write` | 2 `uncanonical-effects` (`both`, `main`) | 2 | 2 (a written private clause is still checked) | 2 | Same |
| 10b | Same body, no private clause | 1 `missing-effect` + 1 `uncanonical-effects` | 2 | 1 (`main`) | 1 | Same at `main` |

In every case both designs produced identical `wzi effects` inferred rows, identical
`wzi capabilities` manifests, identical `--deny-all` refusals, and identical program output
under `--allow`. On the five real examples with private clauses, the A source and the
B-style source also produced byte-identical manifests, identical `wzi run` output,
identical launch refusals, and identical `wzi test` results. Under A, `wzi run` refuses a
program whose private clauses are stale until `wzi fix` runs; under B it runs.

The row that decides the comparison is case 2, repeated by cases 4 to 6: a private
function starts exercising authority that some boundary above it already permits, and
design B shows nothing anywhere in the source. Case 7 is the partial form: B reports the
new effect on `close`, because `close` is a lifecycle boundary and keeps its clause, but
`touch`, which inherits the effect on its unwind path without naming `close`, shows
nothing. Under A each such change is a one-line signature diff on the function that
changed, plus one on each private caller up to the first function whose clause already
covers it.

### Queries

On `read_file.wzi`, hover on the call to `load_names` and `allowedEffects` inside its body:

| Query | A (accepted source) | B (prototype, private clause stripped) |
| --- | --- | --- |
| `hover` → `effects` | `["fs.read"]` | `[]` |
| `allowedEffects` inside `load_names` | `["fs.read"]` | `[]` |
| `symbols` → `load_names.effects` | `["fs.read"]` | `[]` |

The B answers are wrong, not merely different: they read the written clause, and B has
removed it. Every query that today reads `declared_effects` would have to be rewritten to
read the inferred summary for private functions and the ceiling for public ones, and
`allowed_effects` would need a new definition (§6, question 5).

## 6. The semantic questions

**1. What does a deliberately written private clause mean under B?** It has to mean the
exact current effects. Treating it as a ceiling turns `dead-effect` into a warning on
private functions, which ADR-0034 rejects explicitly: privately "there is no compatibility
to protect and an unused clause is simply wrong." But "exact" creates two classes of
private function, maintained and unmaintained, and once an author writes a clause,
`wzi fix` rewrites it forever; the only exit is deleting it by hand. That is precisely the
state the brief asked B not to leave: private clauses optional, tooling still restoring
the ones that exist. The prototype confirmed it (case 10a: a written private clause is
canonicalized under B exactly as under A).

**2. How does an author promise a sensitive private function stays authority-free?** Under
A a bare signature is the promise, checked in both directions, at no cost. Under B there is
no spelling: the grammar has no empty `uses` list and no `pure` marker, and the brief
forbids inventing syntax without corpus evidence. The corpus offers none: no accepted
example needs to assert freedom on a private function beyond what its bare signature
already says under A. B leaves this unresolved or adds a construct.

**3. Should `close` and other compiler-invoked hooks always require a clause?** Under B,
yes, because the compiler calls them from places that name nothing, and the corrected
prototype held a bare `close` to no authority (case 7 reports at `close`). But the clause
on `close` does not rescue `touch`: the caller that inherits the effect on its unwind path
still writes nothing. Under A the inheritance is visible on `touch` by
construction; `resources.wzi` keeps it as a design test for the rule.

**4. Does an omitted `pub fn` clause mean an empty ceiling?** Today, yes: `pub fn quiet`
with no clause is held to no authority (case 3 reports at its ceiling in both designs).
Requiring every `pub fn` to write a contract would need a spelling for the empty ceiling,
which is question 2 again. Keep the empty-ceiling reading under either design.

**5. What should hole and completion queries answer inside a bare private function under
B?** Not the empty list they answer today (§5, Queries). The honest answer is "whatever the
nearest written boundaries above this function permit", which is the intersection of the
ceilings of every `main`, `pub`, or written-clause function that reaches it. That is a new
path-dependent query with no single answer for a helper shared by two boundaries, and the
`fits` ranking would need the same intersection. Under A the answer is the function's own
clause, one line, already implemented.

## 7. The prototype

Design B was prototyped as one guard at the top of `verify_clauses`: when the environment
variable `WIZZY_PROTOTYPE_BOUNDARY_USES` was set, a non-`pub` function with no written
clause was skipped unless it was `main` or a resource `close` hook. A bare `close` is the
empty lifecycle boundary: it is held to no authority, so a `close` that starts printing is
reported at `close`. Nothing else changed: inference, manifests, launch checks, hover, and
`fits` ran unmodified, which is what made the query gap in §5 observable. The guard was
removed before this document was written, and the tree carries no trace of it.

**Correction (2026-09-05).** The first committed version of this study (`3e97f1a`)
prototyped a broader policy than the design B it defined: its guard also skipped bare
`close` hooks, and its B-style sources stripped `uses io` from both `close` functions in the
corpus. That counted case 7 as fully invisible and `close`'s clause as removable. The
experiment was re-run with `close` kept as a boundary. What changed: case 7 now produces
one diagnostic and one edit under B (on `close`, none on `touch`); the count of private
clauses B omits fell from 11 to 9, the singleton `uses io` clauses it omits from 7 to 5,
and the characters removed from 105 to 89; the `close`-stops-printing churn row under B
rose from 0 to 1 signature; and "five of seven changes invisible" became "four of seven
invisible, a fifth visible only on `close`". Every table and sentence above and below
carries the corrected figures. The recommendation did not depend on the difference.

## 8. Safety results

Every invariant in the brief was checked on both designs.

- Every function receives a full inferred summary, clause or no clause: `wzi effects`
  rows were identical between accepted source and B-style source on all five affected
  examples and all ten experiments.
- Omitting a private clause never stops propagation: cases 1 to 7 all reached `main`.
- `main` and `pub` ceilings reject authority outside their contracts under both designs
  (cases 1 and 3).
- Launch restriction and manifests read inferred effects under both designs: identical
  refusals and manifests throughout.
- Callback, closure, recursion, cleanup: sound under both (cases 4 to 7); the difference is
  disclosure, not inference.
- Unknown code never appears authority-free: **this did not hold on the current tree** in
  three human renderings, independent of A or B. A body containing `???` marks its summary
  `unknown`, and the JSON said so, but `wzi effects` printed `helper — authority-free`,
  `wzi doc` printed "inferred authority: none", and `wzi capabilities` exited 0 with no
  incompleteness note because a hole is a warning and `unsoundness` looked only at error
  diagnostics. Fixed in this pass: `wzi effects` prints
  `nothing found yet (incomplete: a hole or unresolved call may add more)` and appends the
  same note to a non-empty row; the doc renderer and its JSON carry an `unknown` field and
  render "incomplete"; `authority::unsoundness` also reports when the summary of `main`,
  any `pub` function, or any test is unknown, so the manifest says it may understate and
  exits non-zero. Tests: `a_hole_says_the_manifest_may_understate`,
  `an_incomplete_summary_is_not_rendered_authority_free`,
  `an_incomplete_summary_is_never_rendered_authority_free`.
- Public declared ceilings remain distinct from inferred use: unchanged; case 9 shows the
  reserved set shrinking in `wzi effects` with no source change under either design.
- Stored-function effect rows: unaffected; both designs refuse `escaping-effectful-fn`
  identically, and effect rows in types remain v0.3.
- Native and component boundaries: none exist yet; nothing here makes one look safer.

## 9. Tooling consequences

Under A, nothing changes. The investigation surfaced three improvements, one landed:

1. **Landed.** Incomplete summaries are never rendered as authority-free (§8).
2. **Recorded, not built.** `missing-effect` names the function and the effect but not the
   path: `main uses fs.read but its signature does not say so` is true and unhelpful when
   `fs.read` arrived through `mid` and `helper`. A note carrying the shortest propagation
   path, and whether it came through a callback or cleanup, would help under either design.
   Under A it is a convenience, because the diagnostics on `helper` and `mid` already mark
   the path; under B it would be load-bearing, because `main` would be the only diagnostic.
3. **Recorded, not built.** Hover on a `pub` function shows its ceiling only; `wzi effects`
   and `wzi doc` show ceiling and inferred side by side. Hover could do the same.

Had B won, the following would all have had to change together, because each reads the
written clause: `allowed_effects`, `hover`, `symbols`, `fits`, `wzi fix` (stop inserting on
private helpers, keep canonicalizing written ones, keep public headroom), the `wzi merge`
driver (clauses would disappear from private functions, so its unique-name matching stops
mattering there), the doc renderer, and `wzi effects`, which would need to label a bare
private row "inferred, no contract" against a written one. Semantic effect review would
have to move entirely into `wzi effects` diffs, because cases 2, 4, 5, and 6 leave no
source trace.

## 10. The strongest argument for each design

**For B.** Four of seven in-module effect changes produced zero diagnostics and zero edits,
against one to three each under A, and a fifth (cleanup) produced one on `close` where A
produced two; `resources.wzi` reads more uniformly without four inherited copies of
`uses io`. Effects tend to concentrate in `main`: 23 of 34 example clauses are
there already, so B's clauses are where most clauses already are. The corpus's only large
program needs nothing from either design.

**For A.** Those same five changes are exactly the ones a reviewer of agent-written code
needs to see: a helper that starts printing, reading, or closing something behind a
boundary that already permits it. Under A each is a one-line signature diff on the
function that changed; under B it is invisible in source and visible only to someone who
runs `wzi effects` on both revisions. ADR-0008 named this failure mode when it chose the
dial ("declare-only-at-public-boundaries hides effect creep inside modules") and named the
mitigation for churn ("diff-tooling that folds machine-maintained lines, not weakening the
dial"). The churn it feared did not appear: 11 clauses in 71 example functions, none in 151
rehearsal functions, a five-signature worst case. B also costs a bare signature its meaning
(question 2), turns every clause-reading query wrong until rewritten (§5), and creates the
maintained-versus-unmaintained private split (question 1).

## 11. Recommendation

**Keep design A.** The language, the spec, and the ADRs are unchanged. The evidence the
brief asked for, real programs that hurt, was looked for in every accepted example and the
rehearsal and was not found. What the comparison found instead was a disclosure defect that
applies under either design and is now fixed.

The next available ADR number is 0125. No ADR was written, because CONTRIBUTING rule 3
requires new evidence to supersede, and this pass produced evidence for the standing
decision.

## 12. Unresolved owner decisions

None are required to keep A. Recorded for the record, in case B is ever reopened:

- the spelling of an explicit authority-free promise on a private function;
- whether compiler-invoked hooks (`close`) must always write a clause;
- the definition of `allowed_effects` inside a bare private function;
- whether a written private clause is exact or a ceiling (this study says exact, and that
  the consequence is the maintained/unmaintained split).

## 13. Evidence that would justify revisiting

- A real Wizzy codebase, not a fixture, in which machine-maintained private clause lines
  are a measurable share of reviewed diff lines and reviewers report missing real changes
  among them. The corpus today has zero standalone clause lines and eleven inline ones.
- ADR-0041 corpus-harness triage reporting the cascade of `missing-effect` diagnostics up a
  private call chain as "the language made this hard to say", rather than as a diagnostic
  that did not teach. Improvement 2 in §9 is the response to try first.
- A program in which the ratio of private effectful functions to boundary functions is
  large enough that `wzi fix` rewrites tens of signatures for one body change. The observed
  maximum is five.

## Files this pass touched

- `crates/wizc/src/authority.rs`: `unsoundness` also reports an unknown summary on `main`,
  any `pub` function, or any test.
- `crates/wzi/src/main.rs`: `wzi effects` never prints `authority-free` for an unknown
  row and appends an incompleteness note.
- `crates/wizc/src/docgen.rs`: `Entry.unknown` and its rendering.
- `crates/wizc/tests/authority.rs`, `crates/wizc/tests/docs.rs`, `crates/wzi/tests/cli.rs`:
  the three tests above, with fixtures under `tests/fixtures/embedded/programs/`.
- `docs/decisions/0008-effects-dial-3.md`: one sentence under "Revisit if" pointing here.
- `docs/research/README.md`: the index row for this report.

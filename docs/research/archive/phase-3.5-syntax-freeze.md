# Phase 3.5 — Syntax and Style, Before the Freeze

> **Archived 2026-09-06.** A retired plan, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

- Status: **historical checkpoint — every entry is decided, implemented, and reconciled**
- Opened: 2026-08-24 · Evidence verified against `d66b995`, re-verified at `b2ecadd`
- Decided: 2026-08-25, in [ADR-0043](../../decisions/0043-try-precedence.md) through
  [ADR-0064](../../decisions/0064-tag-protocol-deferred.md), with follow-on type and evidence
  decisions through [ADR-0068](../../decisions/0068-leetcode-evidence.md)
- Retained as: evidence for the completed syntax-freeze migration

> **This file is not a live agenda.** All thirty-one entries below were decided in one
> session on 2026-08-25 and are recorded in `docs/decisions/`; the accepted implementation
> and normative reconciliation are complete for the pre-package surface. Where an entry's
> historical text below disagrees with a record, **the record governs**. The problem
> statements are retained as evidence for the decisions and migration, not as open work.
>
> [ADR-0117](../../decisions/0117-one-spelling-per-loop-intent.md) later superseded the
> one-keyword conclusion: current source uses `for` for iteration, `while` for pre-test
> repetition, and `loop` for internal-exit repetition. The E1/E2 text and old snippets
> below remain unchanged as the historical evidence that led through ADR-0061 to that
> later decision.
>
> An audit pass over the decided set found eleven interactions no single entry had
> considered — an interop escape that [ADR-0055](../../decisions/0055-naming-is-checked.md)
> needed, a scope leak between
> [ADR-0050](../../decisions/0050-construction-and-patterns.md) and
> [ADR-0052](../../decisions/0052-imports-name-their-binding.md), and a byte-versus-character
> disagreement in `s[a..b]` that
> [ADR-0057](../../decisions/0057-strings-count-characters.md) had left open. Each is resolved
> in the record that owns it.

Every evidence-bearing entry was reproduced again before the phase opened, sixty-five
commits after the first pass. Five had moved — **N2**, **N5** and half of **E5** were
answered in the implementation, **D1**'s diagnostic half was taken in `c4ba44f`, and
**N4**'s quoted chapter text had changed — and each says so where it stands. An entry
answered in code is not a closed entry here: the exit gate asks for a record, and "the
compiler already does this" is the argument a record makes, not a substitute for one.

Two entries were **wrong**, not stale. **E1** offered as an option a loop form
[ADR-0019](../../decisions/0019-one-loop.md) already decided and the compiler already runs,
which would have spent a working session deciding something decided. And **E3** had its
cause backwards — `try` does not fail to reach the second call, it reaches past it. Both are
restated as the questions that survive. This is the argument for A2 in a second key: the
slate is prose, so nothing checks it either.

A **prior-art pass** over every entry followed — design documents, RFCs and practitioner
threads for what other languages decided. It revised the shape of six entries, closed the
diagnostic half of **C1**, **L2** and **E3**, and opened four questions this slate did not
have, which are **Part F**.

## What this is, and why it sits in `spec/`

[ROADMAP.md](../../../ROADMAP.md) sequences v0.4 as self-hosting, and gates it on one
stability condition — the memory model "closed and stable through one full version" — on
the argument that *a compiler written on shifting aliasing rules gets rewritten*. The same
argument applies to surface syntax, more mechanically, and is written nowhere.

This is the slate of everything about **syntax and style** that is still open, wrong, or
deferred-without-deciding. It lives in `spec/` because every entry is a question about what
a chapter in this folder should say, and it is the only file here that is not normative.

**It opens questions on purpose**, which is the one thing
[CONTRIBUTING.md](../../../CONTRIBUTING.md) §1 forbids a corpus document to do — so the
exemption is stated rather than assumed. These are the forks that have to be resolved
*before* syntax locks, and collecting them somewhere is the only way to resolve them as a
set rather than one at a time as each is tripped over. The terms are the same ones
[the 2026-08-24 corpus review](review-2026-08-24.md) ran under: every entry
terminates in a decision record. This file was to be deleted by those records; it is
retained as evidence instead. An entry still open when the exit gate is tested is a failed phase, not
a deferred one.

Phase numbering follows the roadmap's informal usage — "Phase 4" is v0.4 — so this sits
between v0.3 and self-hosting.

## The deadline

| Freeze point | What changes |
| --- | --- |
| **Now → v0.3** | Cheapest window. No users, no packages, an 826-line corpus across 17 programs. |
| **v0.3 packages** | Effect-aware semver and `diff_certificate` ([ADR-0034](../../decisions/0034-effect-versioning.md)) land, and third-party code exists. A syntax change becomes ecosystem-breaking. |
| **v0.4 self-hosting** | Hard freeze. Bootstrapping means the *old* syntax must build the *new* compiler, so every change is a two-stage migration of an artifact written in the thing being changed. |

Three things already built make a change cheap today, and they are why this phase is small
rather than a rewrite: `wzi fmt` round-trips source byte-for-byte over a lossless tree and
is gated by a test that formatting never changes a program's syntax tree; the 17 golden
files under [crates/wizc/tests/golden/](../../../crates/wizc/tests/golden/) hold *output*, so
no semantics-preserving syntax change touches them; and the keyword table is one function
in [token.rs](../../../crates/wizc/src/syntax/token.rs).

## Part A — Readiness

Not forks. Work, and it gates Part D.

### A1. Embedded test programs become migratable — complete

332 Wizzy programs are embedded in the Rust test suite as **escaped** string literals —
`assert_code("fn f() {\n    let x = 1\n}\n", "immutable")` —
and [check.rs](../../../crates/wizc/tests/check.rs) alone held 67 at `d66b995`. The count has
only grown since. Not one of them is a raw string: the handful of `r"..."` literals that
have arrived hold escape sequences and a Windows path, and no Wizzy program is written as
one.

At the phase opening, `wzi fmt` could not reach any of them. This was the largest manual
cost in any syntax change, was invisible in the corpus, and grew with every feature. The
required correction was to extract them to `.wzi` fixtures so the migration engine the
project already trusts could see them.

Completed in `9035c2e`: embedded programs, syntax-error cases, layout inputs, and assembly
templates now live under `crates/wizc/tests/fixtures/embedded/`, with an integrity test that
checks their taxonomy and reachability.

### A2. The spec's code fences get checked by the build — complete

[README.md](../README.md) claimed at the phase opening: *"every code sample in them follows
every accepted decision record — samples are the first place a contradiction shows up."*
At that point, nothing in the repository parsed a Markdown fence across the 70 `wzi`
fences in this folder's chapters. The claim was not enforced,
and Part B is four contradictions it should have caught — one of which
([the first corpus run](../../../generated/runs/2026-08-24-opus-5.md), finding 11) cost a
generator real attempts, and two of which it *still* would not catch, because they are prose
rather than fences. Scope A2 with that in mind.

This matters past ordinary doc rot, because these chapters are the **only allowed context**
for the generated-corpus harness ([ADR-0041](../../decisions/0041-evidence-source.md)). A
rotted spec poisons the evidence channel meant to say whether a syntax decision was right.

The project believes in this class of check three times over —
[claims.rs](../../../crates/wizc/tests/claims.rs) on evidence classes,
[links.rs](../../../crates/wizc/tests/links.rs) on link targets,
[docs.rs](../../../crates/wizc/tests/docs.rs) on doc comments. This was the missing fourth. It
needed an opt-out marker, because several chapters teach errors on purpose.

Completed by [spec_fences.rs](../../../crates/wizc/tests/spec_fences.rs): it walks every
Markdown file below this folder, parses CommonMark fence length and indentation, and
syntax-checks every `wzi` fence. The sole opt-out is `wzi no-parse`, reserved for a
deliberately invalid or non-program fragment; unknown policies fail the same gate.

### A3. A second model runs the harness — *partly done*

[The first run](../../../generated/runs/2026-08-24-opus-5.md) landed in `9d68934`: 16 programs,
two independent generators, four compiler bugs fixed, four bucket-3 findings. Its own method
note is the constraint that remains:

> Nothing here is confirmed as a language property until a second model has run the same
> tasks — the two independent hits on sort-by-key are suggestive, and are still one model.

So A3 is not "run the harness" any more. It is **one more run on a different model**, and it
is what separates *the language is hard to say this in* from *this model is bad at Wizzy*
for entries C3, E1 and E2 below. Nothing A3-gated is decided before it.

## Part B — Defects, closed

Four places where the corpus contradicted itself or the compiler, found while assembling
this slate. **Resolved in `d66b995` and `8153f65`**, and recorded here because they are the
argument for A2 rather than open work.

| | Defect | Resolution |
| --- | --- | --- |
| B1 | [ADR-0037](../../decisions/0037-surface-forks.md) §3 specified `Other(rendered: String, …)`; named enum payloads are not Wizzy ([03](../../spec/03-types.md)), so an accepted ADR named an unwritable type | `Other` is positional; ADR carries a correction note |
| B2 | [08 — Strings](../../spec/08-strings.md) specified `struct TemplateValue<T>`; ADR-0037 §3 replaced it with an `enum`, silently dropping `expr` and `format` | `TemplateValue` stays the per-hole record and wraps a new `TemplateScalar` enum; `expr` and `format` stand |
| B3 | [01 — Lexical](../../spec/01-lexical.md) claimed naming conventions were "enforced by `wzi fmt` as warnings"; nothing enforced them | now "not yet machine-enforced" — the fork moves to N1 |
| B4 | `escaping-effectful-fn` advised "take it as a parameter instead of returning it"; doing so was rejected again ([run finding 8](../../../generated/runs/2026-08-24-opus-5.md)) | escape inference landed; both spec sites reworded; `explain.rs` rewritten in `c4ba44f` |

**Two things worth carrying forward.**

*B1 and B2 were coupled, and neither could be fixed alone.* Restoring `expr` and `format`
while making `Other` positional would have made every variant a triple —
`Int(Int, String, Option<String>)`. The shape that resolves both splits the scalar payload
from the per-hole record, and is writable v0.1 Wizzy today (verified at `d66b995`: it runs,
prints `user.id = 7`, and its declarations are canonical under `wzi fmt`). **This reshapes
an accepted ADR and wants ratification** — it is the one item here that is not merely
clerical.

*B3 and B4 are the same defect shape, twice in one week:* a chapter asserting a behaviour
that was never implemented — naming enforcement in [01](../../spec/01-lexical.md), escape inference in
[05](../../spec/05-functions.md). Both are **prose, not fences**, so A2's fence checker would have
caught neither. If A2 is scoped to fences only, this class stays uncaught; two instances in
a week is a rate, not a coincidence.

## Part C — The style slate

What code *looks* like, given the syntax.

**N1. Are naming conventions enforced, and by what.** **Options:** `wzi fmt` warns, as
chapter 1 already claims · `wzi check` errors, making conventions part of the language
(Go's answer, and it rules out `UpperCamelCase` locals forever) · `wzi fmt` rewrites names,
which no formatter does because it breaks call sites · drop the claim. **Decides it:**
whether an unenforced convention is worth specifying. The corpus's bias is strong — one
canonical format at 90 columns, no options — and the same argument runs for names. Weigh
against: Wizzy has no lint-suppression syntax, so a warning nobody can silence is a warning
people learn to ignore.

**N2. Unused bindings — *evidence-bearing, half answered in `f8b3354`*.** The finding was
that neither unused locals nor unused loop variables were diagnosed, which
[the run](../../../generated/runs/2026-08-24-opus-5.md) records as surprising a generator *"given
how strict `unused-result` is"* — discarding a value an error, binding one and ignoring it
silent. Both are `warning[unused-binding]` now, on locals and on loop binders alike, with
parameters and `resource` bindings exempt for reasons the code states.

What is left is the sharper half. It is a **warning**, where `unused-result` is an error,
so the inconsistency is narrowed rather than gone; and `_name` still means nothing —
verified at `b2ecadd`, `let _unused = 42` warns exactly as `let unused = 42` does, so only
bare `_` silences it. Decide both, together: a convention that reads as "deliberately
unused" and is not one is worse than no convention.

**N3. Doc comment structure.** [ADR-0007](../../decisions/0007-comments-doc-comments.md) settles
`///`, and [docs.rs](../../../crates/wizc/tests/docs.rs) enforces that the first paragraph
reaches hover, the rendered page and every query-API client. Undecided: whether a doc comment
has *sections* (parameters, returns, panics, examples), and whether examples in one are
checked the way A2 will check chapter fences. Expensive at v0.3, not v0.4 — it is the shape
of every package's rendered docs.

**N4. Block comments.** [01 — Lexical](../../spec/01-lexical.md): "There are no block comments." The
"in v0.1" qualifier is gone and `/* ... */` is a compile error naming itself, so the chapter
now reads as permanent — and no ADR gives a reason, which is a deferral wearing a decision's
clothes and now wearing a firmer one. Either an ADR says why line comments are the whole
story — defensible: they nest badly and `///` already exists — or `/* */` lands before the
freeze.

**N5. `Float`'s `Show` renders `2.0` as `2` — *evidence-bearing, answered in `209614c`*.**
`print("{2.0}")` emitted `2` while `0.25` emitted `0.25`, and it was unspecified anywhere.
[The run](../../../generated/runs/2026-08-24-opus-5.md) records that a generator found it in its
own output and *"could not have predicted it"*. In a language where `Int` and `Float` never
mix implicitly, printing a `Float` indistinguishably from an `Int` makes output quietly
wrong.

Taken: a finite `Float` always carries a point or an exponent, `1e300` stops printing three
hundred digits, and a format spec still overrides both — `"{2.0:.0}"` is `2`, because that
is what it asked for. [03 — Types](../../spec/03-types.md) says so with the cases; three golden files
and six expectations moved with it. Verified at `b2ecadd`. **What remains is the record**:
this is a `Show` decision, so it is the rule for every interpolation in every program, and
it is currently a rule the chapter states and no ADR decided.

**N6. The formatter's canonical style is confirmed frozen.** 90 columns, one style, no
options, comments and blank lines carried across. Built, idempotent on the corpus, gated.
Nothing here proposes changing it — the entry exists so "the format is frozen" is on the
record rather than an absence of one, since A1 makes the formatter the migration engine for
everything else.

## Part D — The syntax slate

What was observed · options · what decides it. **evidence-bearing** entries were reproduced
against `d66b995`; **structural** entries follow from a corpus rule rather than an observed
failure.

### Lexical

**L1. No multi-line or raw strings — *evidence-bearing*.** A newline inside a literal is
`error[unterminated-string]`. Every string is one line, always interpolating, escapes only. A
compiler is largely a program that emits multi-line text; so is every test fixture A1
extracts. **Options:** triple-quoted or indented block strings · a raw form suppressing
interpolation and escapes · keep. **Decides it:** interaction with always-on interpolation
([ADR-0006](../../decisions/0006-string-interpolation.md)) — a raw string that still interpolates
is not raw, and one that does not is Wizzy's second string syntax, which chapter 8 exists to
prevent. The sharpest tension on the slate.

**L2. `::` is reserved and unused — *structural; it earns its keep now*.** Chapter 1: "`::` is
reserved (unused in v0.1)." A held token with no claimant, and one that said nothing —
`let x = std::io` came back as "expected a newline to end the statement", naming neither the
token nor the fix. It is `error[no-path-colons]` now, with a machine-applicable `.`, which is
how `while` teaches `for`. Spend it or shut it permanently; the third option, releasing it,
now costs a good error.

**L3. `String.len()` was bytes; there is no `Char` — ~~*evidence-bearing*~~ *closed by
[ADR-0057](../../decisions/0057-strings-count-characters.md).*** The observed state was that
`chars()` returned `List<String>` of one-code-point strings while `s.len()` counted bytes.
The decision keeps the one-character `String` model, makes eventual `len()` count code
points, names encoded length `byte_count()`, and removes bracket slicing in favor of
unit-explicit `slice(range)` and `byte_slice(range)`. ADR-0104 closed the planned
ADR-0063 transition before the first release because no byte-semantic compatibility
baseline existed; `String.len()` now counts code points.

**L4. `?.` cannot continue a line — *evidence-bearing*.** [01](../../spec/01-lexical.md) rule 3
continues a line only when the next one starts with `.` — deliberately a single token. So an
optional chain can never break across lines: `wzi fmt` refused every `a?.b?.c` past 90
columns until `c4ba44f` taught it to overflow instead, the treatment every unbreakable
construct gets. **Options:** `?.` joins the leading-dot continuation rule · keep, and chains
overflow. **Decides it:** whether `?.` is the optional-chain spelling of `.` — long chains
are its natural habitat — or a continuation line opening with `?` reads as noise; the rule's
whole value is that exactly one token continues.

### Declarations and construction

**D1. Variant qualification is asymmetric — *evidence-bearing*.** Construction requires
`Color.Red`; patterns accept bare `Red`. But `Some`, `None`, `Ok` and `Err` construct bare,
being prelude values — so the rule a learner induces from the prelude is false for their own
enums. The diagnostic half was taken in `c4ba44f`: a bare name that is a variant of an enum
in scope is answered `did you mean `Color.Red`?` rather than the nearest prelude function by
edit distance. The asymmetry itself stands, verified at `b2ecadd`. **Options:** qualify
everywhere including the prelude · allow bare construction where one enum in scope has that
variant · keep, now that the diagnostic teaches the rule.

**D2. Struct patterns and struct construction disagree about labels — *structural; the false
claim is gone*.**
Construction requires every label: `User(id: 1, name: "Ada")`, and leaving one out is
`missing-fields`. A pattern takes positional shorthand *and* a label with a rest —
`User(id, name)` and `User(name: n, ..)` both compile, and the chapter documented neither
while claiming patterns "mirror call-syntax construction". The claim is what was wrong: a
constructor supplies values and a reader should see which, a pattern selects. [06](../../spec/06-pattern-matching.md)
now says that, with both forms shown.

**Still a fork:** whether the asymmetry is worth keeping at all, and it doubles if B1 admits
named variant payloads.

### Control flow

**E1. `for { }` as the infinite loop reads poorly in scanning code — *evidence-bearing,
A3-gated*.** [ADR-0019](../../decisions/0019-one-loop.md) unified looping on `for`. Every loop in
[examples/v0.1/](../../../examples/v0.1/) is an iteration and supports it. A hand-written lexer is
the first program to disagree:

```wzi no-parse
for {
    if i >= cs.len() { break }
    let c = cs[i]
}
```

Five of these appeared in one 230-line tokenizer. The guard-and-break prologue does what a
condition would, one line lower and one indent deeper. **Standing: weak** — one program, one
author who already knows the language. Recorded because a self-hosted compiler is *made of*
lexers.

**The entry's own diagnosis was wrong, and correcting it is the finding.** It offered "a
superseding ADR admitting `for cond { }`" as an option; `for cond { }` is
[ADR-0019](../../decisions/0019-one-loop.md)'s **form 2**, [04](../../spec/04-expressions-and-control-flow.md)
teaches it under that number, and it compiles and runs at `b2ecadd` — `for i < cs.len() { }`
is exactly what those five loops could have said. So nothing here is a syntax fork. What is
left is a question with a smaller shape: an author who knew the language wrote form 3 with a
guard five times where form 2 fits, which is evidence about **which form the language leads
you to**, not about which forms it has. **Options:** keep, and let A3 say whether a second
model reaches for the guard-break too · a diagnostic or a lint that names form 2 when a
`for { }` opens with `if <cond> { break }` · nothing, if the second run does not reproduce
it.

[ADR-0106](../../decisions/0106-mutating-iteration-is-an-exclusive-element-projection.md)
later completed `for inout x in &xs`. It is a mutation mode of form 1, not a fourth loop
shape: the same front-to-back List iteration owns each element projection and writes it
back. The three control shapes in ADR-0019 remain closed.

**E2. No `if let` or `while let` — *evidence-bearing, A3-gated*.** [06](../../spec/06-pattern-matching.md)
names its own reopening condition: "sugar is added only if the example corpus shows it earning
its complexity." The corpus now exists.
[Run finding 12](../../../generated/runs/2026-08-24-opus-5.md): draining a channel is a five-line
`for { match … { None => { break } } }`, which generator B called *"the most boilerplate in any
of the eight programs"* while noting *"it reads fine"*. Note E1 and E2 interact — a condition
form on `for` would not help here, and `while let` presupposes a `while` that does not exist.

**E3. `try` does not distribute over an operand — *evidence-bearing; the diagnosis was
backwards, and the diagnostic is fixed*.**
[07 — Errors](../../spec/07-errors.md) gives `try parse(read_line()) + parse(peek())` as the example, and
the compiler rejected it as arithmetic on a `Result`. This entry read that as `try` failing to
reach the second call. It reaches too far: the operand runs to the end of the expression, so
the line is `try (parse(a) + parse(b))` — and a *nested* `try` does the same, so
`x + try parse(b) + c` is `x + try (parse(b) + c)`, which nothing said anywhere.

No operator in Wizzy produces a `Result`, so an operator handed one is always this rule. That
is `error[try-scope]` now, whose span is the operand, and chapter 7 states the rule with both
shapes written out. Swift, whose scoping this is, goes one step further and refuses the shape
in the *parser* — `'try' cannot appear to the right of a non-assignment operator` — which is
strictly clearer and rejects `a && try f()`, which compiles here today.

**What is left is two questions, not one.** Whether `try` should *distribute* over every
fallible subexpression — making the chapter's original example legal — turns `try` from an
operator into a **scope** and has to say what happens to a `Result` meant as a value inside it;
that is still the largest semantic entry on the slate. And separately, whether to adopt Swift's
parse-level refusal, which costs an expressible form and buys a rule a reader can apply without
knowing precedence.

**E4. A statement in a match arm needs a block — *evidence-bearing*.** `Err(e) => return Err(e)`
is `error[not-an-expression]`; the braced form is required. The diagnostic teaches the fix. The
fork is whether the brace should be needed in the one position where a statement in tail
position is unambiguous. Low stakes; listed because a freeze is when small things get spent or
dropped.

**E5. Ranges are not first-class — ~~*evidence-bearing*~~ *closed by
[ADR-0051](../../decisions/0051-ranges-are-values.md).***
`Range` is now an ordinary `Int`-bounded value that can be bound, passed, returned, stored,
iterated, compared, and used as a map key. Lists accept computed Range values for reads,
assignment, and inout paths; Strings use the unit-explicit named operations decided by
[ADR-0057](../../decisions/0057-strings-count-characters.md). Iteration treats backwards ranges
as empty, while slicing deliberately rejects a start past its end. Exclusive equal bounds
are empty and inclusive equal bounds contain that one value.

**E6. `for` binder destructuring is specified only for `Map` — ~~*evidence-bearing*~~ *closed*.**
It works generally, and [the run](../../../generated/runs/2026-08-24-opus-5.md) records two
programs depending on that. [04](../../spec/04-expressions-and-control-flow.md) now says so: the binder is
an irrefutable pattern and `for (n, name) in pairs` is the same rule as `for x in xs`. Nothing
here was a fork — the spec understated what the language does, which is the safer direction to
be wrong in and still wrong. Kept on the slate only until the record says the general rule is
the intended one.

**E7. Tuples have no field access — *structural*.** Destructuring only, no `.0`/`.1` "in v0.1".
The qualifier defers rather than decides. Tuples exist to serve multiple returns and map
iteration; whether that is their whole job is the question — and E5's decorate–sort–undecorate
idiom (C3) leans on tuples hard.

### Calls and resolution

**C1. UFCS and first-class function fields collide — ~~*evidence-bearing*~~ *closed by
[ADR-0049](../../decisions/0049-callable-fields.md).*** A callable field supports ordinary
dot-call syntax. When a callable field and a UFCS target both fit the written call, the
compiler refuses the ambiguity and offers exact spellings for each interpretation. Labels,
`inout`, arity, and defaults participate in call-shape filtering; neither importing a
function nor adding a field can silently retarget an existing call. The current checker
checks argument types, generic bounds, closures, and mutable-place requirements in isolated,
reversible input-local probes as specified by
[ADR-0070](../../decisions/0070-dot-call-viability-is-input-local.md).

**C2. Imports have no renaming and no glob — ~~*structural*~~ *closed by
[ADR-0052](../../decisions/0052-imports-name-their-binding.md).*** Every import now writes a
mandatory `as` binding. Glob and selective imports remain unavailable.

**C3. There is no way to sort by a key — *evidence-bearing, the strongest entry on the slate*.**
`ps.sort(fn(x, y) { … })` is `error[arity]`; `sort` takes a list and nothing else.
[Run finding 9](../../../generated/runs/2026-08-24-opus-5.md): **both generators hit it
independently**, and generator A called it *"the one task where the program I shipped is
meaningfully worse than the program I wanted, and I never found an intended way"*. The workaround
is decorate–sort–undecorate, which nothing in the spec points at:

```wzi
var keyed: List<(Int, String, Player)> = []
for p in players {
    keyed.push((-p.score, p.name, p))
}
keyed.sort()
```

And **descending on a `String` key is not expressible at all** — the trick is a negated key, and
strings do not negate.

The run names this *"a program that should work and does not, which is the exact condition
[ADR-0016](../../decisions/0016-corpus-split-and-gates.md) asks for. It is the first candidate this
mechanism has produced."* [ADR-0024](../../decisions/0024-derived-traits.md) derives `Ord`
structurally and forbids hand-writing it, which is right and leaves this hole. A compiler also
sorts constantly — diagnostics by span, candidates by rank, effects into the canonical order
`wzi fmt` and `wzi effects` share. **Options:** `sort_by_key(f)` (keeps the derivation, adds one
name, still cannot express descending-by-string without a reverse) · `sort_by(cmp)` (hand-written
ordering through the back door) · a `reversed` wrapper or a descending flag beside the key. **Decides
it:** the descending case, which is what rules the smallest option in or out.

### Words

**W1. Seventeen reserved words are spent or released — ~~*structural*~~ *recorded by
[ADR-0056](../../decisions/0056-reserved-ledger.md).*** Every word is now either claimed by a
recorded feature or held permanently for a teaching diagnostic; `where` and `defer` joined
the permanently shut set. The same record closes the punctuation inventory. Its closure of
`where` and `@` still conflicts with earlier accepted refinement and `@nosuspend` syntax;
that cross-record contradiction needs explicit supersession rather than being hidden as an
open ledger cell.

## Part E — Non-syntax, still pre-v0.4

**P1. The bootstrap subset.** Which Wizzy does the self-hosted compiler use? A decision, not a
discovery, and it sets what must be *stable* rather than merely working: generics, `resource`,
structured concurrency and effect rows each enter it or do not. Narrower means v0.4 starts sooner
and Part D costs less; wider means the compiler is a real test of the language, which is half the
point of self-hosting.

**P2. `std` cannot host a compiler yet — *evidence-bearing*.** There are 60 builtins; `std` is
`fs` (`read_text`, `write_text`, `exists`), `env`, `io.read_line`, `time`, `random`. Three gaps
are hard blockers rather than inconveniences:

| Missing | Why v0.4 needs it |
| --- | --- |
| **Directory enumeration** | `wzi build` walks `src/`. No `list_dir` exists, so a self-hosted compiler cannot find its own inputs. |
| **stderr** | `print` writes stdout only. Diagnostics must not share a stream with program output. |
| **Exit codes** | `wzi check` must fail a CI run. Wizzy cannot set one. |

They belong to [ADR-0028](../../decisions/0028-stdlib-scope.md)'s outer ring under
[ADR-0030](../../decisions/0030-deterministic-simulation.md)'s rule that a minting capability ships
with its simulated twin. Each carries a new effect name, which makes this syntax-adjacent too.

**P3. The gate wording.** Add syntax stability to the v0.4 entry condition beside the memory
model, with the argument this document opens on. One sentence in [ROADMAP.md](../../../ROADMAP.md).

**P4. Migration mechanics, decided once.** If Part D changes anything, how does it reach existing
code? Machine-applicable fixes, `wzi fix`, a tree transform and the merge driver all exist and
have never been composed into a migration. Deciding the shape before the first one is cheaper
than during it.

## Part F — Opened by the prior-art pass

Four entries the slate did not have, found by reading what other languages decided rather
than by tripping over them in a program. Each is syntax, each is cheap now and expensive
later, and none was written down anywhere.

**F1. A trailing `.` does not continue a line — *evidence-bearing*.** Rule 3 continues a line
when the next one *starts* with `.`; nothing continues a line that *ends* with one. Ruby
accepts both and has argued the trade for a decade: leading dots give better diffs and let you
comment out the last link, trailing dots can be pasted into a REPL and tell a forward reader
the line continues.

The cost is not hypothetical here. A session commits each entry as it is given, so a chain
typed or pasted across lines cannot be read — `wzi repl` says so out loud since `82e7a2d`,
because until then it silently rewrote a statement that had already run. **Options:** keep ·
accept a trailing `.` as a continuation too. **Decides it:** whether "one canonical style"
means one *accepted* spelling or one *written* spelling. Wizzy already has the machine for
the second — accepting both and formatting to the leading-dot form costs one entry in a table
the parser consults and changes nothing `wzi fmt` writes.

**F2. Boolean operators are punctuation, and everything else that is control flow is a
word — *structural*.** `&&`, `||` and `!` against `for`, `match`, `try`, `scope`, `spawn`.
Zig's argument for `and`/`or` is not aesthetic: boolean operators short-circuit, so they *are*
control flow, and writing them as ordinary binary operators teaches the wrong mental model of
when the right side runs. Python and Ruby agree; Rust, Go, Swift and C inherit the punctuation
rather than argue for it. It also frees `&` and `|` for the bitwise operators Wizzy does not
have yet, which is the second half of Zig's reason. **Decides it:** whether short-circuiting is
control flow in Wizzy's own vocabulary. It is everywhere else in the language.

**F3. No diagnostic can be silenced, and no syntax could carry a suppression — *structural*.**
There are no attributes, annotations or pragmas. Every other language with warnings has a way
to say "I meant it": `#[allow]`, `@SuppressWarnings`, a comment directive — and a 2023 study of
suppression finds heavy use, attributed partly to warnings that fail to explain themselves.

Wizzy's position is defensible and unstated: it has two warnings, the set is closed because
there are no user-defined lints, and each has an escape hatch *in the language* rather than a
directive about the compiler — `_` for an unused binding, `let _ =` for a discarded value. If
that is the rule, it has a consequence worth writing down: **a future diagnostic that cannot
be answered in the language cannot be a warning.** N1 is the first test and fails it — there
is no way to write "this name is deliberately not `snake_case`".

**F4. The punctuation budget is unaccounted for — *structural*.** W1 accounts for all seventeen
reserved words under three headings. No document accounts for a single reserved *character*,
and a character is a name taken from users in exactly the same way. `@`, `#`, `$`, `~`, `^`,
`\` and the backtick are all refused with one generic sentence — `` `@` is not part of Wizzy's
syntax `` — which reserves nothing and teaches nothing. Everything scheduled after v0.3 wants
some of them: tagged strings, attributes if F3 ever needs them, bitwise operators, the
component boundary. Apply W1's three-way split — claimed, permanently shut, unexamined — and
give each shut character the error it can give, the way `::` now has one.

## Exit gate

1. A1 and A2 are merged; `cargo test` fails on an unformattable fixture or an unparseable spec
   fence.
2. A3 has a second-model run recorded in `generated/runs/`, and its bucket-3 findings are on this
   slate or explicitly dismissed.
3. Part B is reconciled — no chapter contradicts an accepted ADR or the compiler.
4. Every entry in Parts C, D, E and F is an accepted ADR, including the ones decided "keep",
   which is a decision and gets a record.
5. The affected chapters are rewritten, the corpus and fixtures are canonical under `wzi fmt` at
   the frozen syntax, and **this file is deleted**.
6. [ROADMAP.md](../../../ROADMAP.md)'s v0.4 gate names syntax stability (P3).

## How the sessions run

One working session per entry, not a document review. Each runs the way
[CONTRIBUTING.md](../../../CONTRIBUTING.md) §4 says — *design from programs inward*:

1. **Write the program first**, both ways, before any prose. If neither version reads better, the
   answer is "keep" and the session is over.
2. **Score it against the evaluation criteria** ([vision.md](../../vision.md)): human usability, AI
   usability, compiler inferability, safety, toolability, performance, complexity budget,
   composability, escape hatch. Favor deletion.
3. **Name the cost** in the units A1 and A2 produce — fixtures touched, fences touched, corpus
   lines touched.
4. **The output is an ADR**, including for "keep".

Suggested order — defects first, then what gets worse with time, then what A3 gates:

> B1 · B2 · B3 · B4 → **C3** · C1 · W1 → E3 · L1 · N5 · N1 → D1 · D2 · L3 · N2 · E5 · E6 →
> N3 · N4 · N6 · L2 · L4 · C2 · E4 · E7 → **E1 · E2** (second-model gated) → P1 · P2 · P3 · P4

C3 leads the forks because it is the only entry the evidence mechanism has actually nominated
under [ADR-0016](../../decisions/0016-corpus-split-and-gates.md)'s condition. C1 and W1 follow because
both entangle with v0.3 work already scheduled. E3 and L1 are placed early despite looking
cosmetic: each argues against a shipped decision rather than filling a gap, and both want room.

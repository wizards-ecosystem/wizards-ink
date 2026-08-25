# Phase 3.5 — Syntax and Style, Before the Freeze

- Status: **temporary working agenda — not normative, not a chapter**
- Opened: 2026-08-24 · Evidence verified against `d66b995`
- Deleted when: every entry below is an accepted ADR and the chapters here say so

## What this is, and why it sits in `spec/`

[ROADMAP.md](../../ROADMAP.md) sequences v0.4 as self-hosting, and gates it on one
stability condition — the memory model "closed and stable through one full version" — on
the argument that *a compiler written on shifting aliasing rules gets rewritten*. The same
argument applies to surface syntax, more mechanically, and is written nowhere.

This is the slate of everything about **syntax and style** that is still open, wrong, or
deferred-without-deciding. It lives in `spec/` because every entry is a question about what
a chapter in this folder should say, and it is the only file here that is not normative.

**It opens questions on purpose**, which is the one thing
[CONTRIBUTING.md](../../CONTRIBUTING.md) §1 forbids a corpus document to do — so the
exemption is stated rather than assumed. These are the forks that have to be resolved
*before* syntax locks, and collecting them somewhere is the only way to resolve them as a
set rather than one at a time as each is tripped over. The terms are the same ones
[the 2026-08-24 corpus review](../research/review-2026-08-24.md) ran under: every entry
terminates in a decision record, and this file is *deleted* by those records rather than
living beside them. An entry still open when the exit gate is tested is a failed phase, not
a deferred one.

Phase numbering follows the roadmap's informal usage — "Phase 4" is v0.4 — so this sits
between v0.3 and self-hosting.

## The deadline

| Freeze point | What changes |
| --- | --- |
| **Now → v0.3** | Cheapest window. No users, no packages, an 826-line corpus across 17 programs. |
| **v0.3 packages** | Effect-aware semver and `diff_certificate` ([ADR-0034](../decisions/0034-effect-versioning.md)) land, and third-party code exists. A syntax change becomes ecosystem-breaking. |
| **v0.4 self-hosting** | Hard freeze. Bootstrapping means the *old* syntax must build the *new* compiler, so every change is a two-stage migration of an artifact written in the thing being changed. |

Three things already built make a change cheap today, and they are why this phase is small
rather than a rewrite: `wzi fmt` round-trips source byte-for-byte over a lossless tree and
is gated by a test that formatting never changes a program's syntax tree; the 17 golden
files under [crates/wizc/tests/golden/](../../crates/wizc/tests/golden/) hold *output*, so
no semantics-preserving syntax change touches them; and the keyword table is one function
in [token.rs](../../crates/wizc/src/syntax/token.rs).

## Part A — Readiness

Not forks. Work, and it gates Part D.

### A1. Embedded test programs become migratable

332 Wizzy programs are embedded in the Rust test suite as **escaped** string literals —
`assert_code("fn f() {\n    let x = 1\n}\n", "immutable")` — and there are **zero** raw
strings in [crates/wizc/tests/](../../crates/wizc/tests/).
[check.rs](../../crates/wizc/tests/check.rs) alone holds 67.

`wzi fmt` cannot reach any of them. This is the largest manual cost in any syntax change,
it is invisible in the corpus, and it grows with every feature. Extract to `.wzi` fixtures,
or at minimum to raw strings, so the migration engine the project already trusts can see
them.

### A2. The spec's code fences get checked by the build

[README.md](README.md) claims: *"every code sample in them follows every accepted decision
record — samples are the first place a contradiction shows up."* Nothing in the repository
parses a markdown fence, across all 68 wzi fences in this folder. The claim is not enforced,
and Part B is four contradictions it should have caught — one of which
([the first corpus run](../../generated/runs/2026-08-24-opus-5.md), finding 11) cost a
generator real attempts, and two of which it *still* would not catch, because they are prose
rather than fences. Scope A2 with that in mind.

This matters past ordinary doc rot, because these chapters are the **only allowed context**
for the generated-corpus harness ([ADR-0041](../decisions/0041-evidence-source.md)). A
rotted spec poisons the evidence channel meant to say whether a syntax decision was right.

The project believes in this class of check three times over —
[claims.rs](../../crates/wizc/tests/claims.rs) on evidence classes,
[links.rs](../../crates/wizc/tests/links.rs) on link targets,
[docs.rs](../../crates/wizc/tests/docs.rs) on doc comments. This is the missing fourth. It
needs an opt-out marker, because several chapters teach errors on purpose.

### A3. A second model runs the harness — *partly done*

[The first run](../../generated/runs/2026-08-24-opus-5.md) landed in `9d68934`: 16 programs,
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
| B1 | [ADR-0037](../decisions/0037-surface-forks.md) §3 specified `Other(rendered: String, …)`; named enum payloads are not Wizzy ([03](03-types.md)), so an accepted ADR named an unwritable type | `Other` is positional; ADR carries a correction note |
| B2 | [08 — Strings](08-strings.md) specified `struct TemplateValue<T>`; ADR-0037 §3 replaced it with an `enum`, silently dropping `expr` and `format` | `TemplateValue` stays the per-hole record and wraps a new `TemplateScalar` enum; `expr` and `format` stand |
| B3 | [01 — Lexical](01-lexical.md) claimed naming conventions were "enforced by `wzi fmt` as warnings"; nothing enforced them | now "not yet machine-enforced" — the fork moves to N1 |
| B4 | `escaping-effectful-fn` advised "take it as a parameter instead of returning it"; doing so was rejected again ([run finding 8](../../generated/runs/2026-08-24-opus-5.md)) | escape inference landed; both spec sites reworded; `explain.rs` rewritten in `c4ba44f` |

**Two things worth carrying forward.**

*B1 and B2 were coupled, and neither could be fixed alone.* Restoring `expr` and `format`
while making `Other` positional would have made every variant a triple —
`Int(Int, String, Option<String>)`. The shape that resolves both splits the scalar payload
from the per-hole record, and is writable v0.1 Wizzy today (verified at `d66b995`: it runs,
prints `user.id = 7`, and its declarations are canonical under `wzi fmt`). **This reshapes
an accepted ADR and wants ratification** — it is the one item here that is not merely
clerical.

*B3 and B4 are the same defect shape, twice in one week:* a chapter asserting a behaviour
that was never implemented — naming enforcement in [01](01-lexical.md), escape inference in
[05](05-functions.md). Both are **prose, not fences**, so A2's fence checker would have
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

**N2. Unused bindings — *evidence-bearing*.** Neither unused locals nor unused loop
variables are diagnosed (verified: `let unused = 42` reports nothing), which
[the run](../../generated/runs/2026-08-24-opus-5.md) records as surprising a generator *"given
how strict `unused-result` is"*. The inconsistency is the finding: discarding a value is an
error, binding one and ignoring it is silent. Decide both together, and decide whether
`_name` means "deliberately unused" — the convention only earns its place if there is a
diagnostic to silence.

**N3. Doc comment structure.** [ADR-0007](../decisions/0007-comments-doc-comments.md) settles
`///`, and [docs.rs](../../crates/wizc/tests/docs.rs) enforces that the first paragraph
reaches hover, the rendered page and every query-API client. Undecided: whether a doc comment
has *sections* (parameters, returns, panics, examples), and whether examples in one are
checked the way A2 will check chapter fences. Expensive at v0.3, not v0.4 — it is the shape
of every package's rendered docs.

**N4. Block comments.** [01 — Lexical](01-lexical.md): "There are no block comments in v0.1."
No ADR gives a reason, so this is a deferral wearing a decision's clothes. Either an ADR says
why line comments are the whole story — defensible: they nest badly and `///` already exists
— or `/* */` lands before the freeze.

**N5. `Float`'s `Show` renders `2.0` as `2` — *evidence-bearing*.** Verified at HEAD:
`print("{2.0}")` emits `2`, while `0.25` emits `0.25`. Unspecified anywhere.
[The run](../../generated/runs/2026-08-24-opus-5.md) records that a generator found it in its
own output and *"could not have predicted it"*. In a language where `Int` and `Float` never
mix implicitly, printing a `Float` indistinguishably from an `Int` makes output quietly
wrong. **Options:** `2.0` always renders a decimal point · keep and specify it · a distinct
debug rendering. This is a `Show` decision, so it is also the rule for every interpolation in
every program.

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
([ADR-0006](../decisions/0006-string-interpolation.md)) — a raw string that still interpolates
is not raw, and one that does not is Wizzy's second string syntax, which chapter 8 exists to
prevent. The sharpest tension on the slate.

**L2. `::` is reserved and unused — *structural*.** Chapter 1: "`::` is reserved (unused in
v0.1)." A held token with no claimant. Spend it or release it.

**L3. `String.len()` is bytes; there is no `Char` — *evidence-bearing*.** `chars()` returns
`List<String>` of one-character strings, so character iteration allocates a list per string. A
tokenizer written for this phase calls it once per file and indexes, which works and reads
acceptably — but `s.len()` meaning bytes while `s.chars().len()` means characters is the
classic trap, and a compiler indexes characters constantly. **Options:** a `Char` type · a
character-count function beside `len` · rename `len` to say which it is · keep.

**L4. `?.` cannot continue a line — *evidence-bearing*.** [01](01-lexical.md) rule 3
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
enums, and the error suggests an unrelated name. **Options:** qualify everywhere including the
prelude · allow bare construction where one enum in scope has that variant · keep and fix the
diagnostic.

**D2. Struct patterns and struct construction disagree about labels — *structural*.**
Construction requires every label: `User(id: 1, name: "Ada")`. The pattern allows bare
positional shorthand: `User(id, name)`. [06](06-pattern-matching.md) says patterns "mirror
call-syntax construction", and here they do not. If B1 admits named variant payloads, this
asymmetry doubles.

### Control flow

**E1. `for { }` as the infinite loop reads poorly in scanning code — *evidence-bearing,
A3-gated*.** [ADR-0019](../decisions/0019-one-loop.md) unified looping on `for`. Every loop in
[examples/v0.1/](../../examples/v0.1/) is an iteration and supports it. A hand-written lexer is
the first program to disagree:

```wzi
for {
    if i >= cs.len() { break }
    let c = cs[i]
}
```

Five of these appeared in one 230-line tokenizer. The guard-and-break prologue does what a
condition would, one line lower and one indent deeper. **Standing: weak** — one program, one
author who already knows the language. Recorded because a self-hosted compiler is *made of*
lexers. **Options:** keep · a superseding ADR admitting `for cond { }`, which is one loop with
an optional condition rather than a second construct · keep and let the guard-break stand.

**E2. No `if let` or `while let` — *evidence-bearing, A3-gated*.** [06](06-pattern-matching.md)
names its own reopening condition: "sugar is added only if the example corpus shows it earning
its complexity." The corpus now exists.
[Run finding 12](../../generated/runs/2026-08-24-opus-5.md): draining a channel is a five-line
`for { match … { None => { break } } }`, which generator B called *"the most boilerplate in any
of the eight programs"* while noting *"it reads fine"*. Note E1 and E2 interact — a condition
form on `for` would not help here, and `while let` presupposes a `while` that does not exist.

**E3. `try` does not distribute over an operand — *evidence-bearing*.**
[07 — Errors](07-errors.md) says one `try` covers its entire operand expression and gives
`try parse(read_line()) + parse(peek())` as the example. The compiler rejects it:
`error[numeric-op]: arithmetic works on Int or Float, not Result<Int, String>`. The chapter now
marks the gap rather than being quietly wrong, but the gap is a fork, not a typo — making it
true turns `try` from an operator into a **scope**, and that has to say what happens to a
`Result` that was meant as a value. This is the largest semantic entry on the slate.

**E4. A statement in a match arm needs a block — *evidence-bearing*.** `Err(e) => return Err(e)`
is `error[not-an-expression]`; the braced form is required. The diagnostic teaches the fix. The
fork is whether the brace should be needed in the one position where a statement in tail
position is unambiguous. Low stakes; listed because a freeze is when small things get spent or
dropped.

**E5. Ranges are not first-class, and their edge is unspecified — *evidence-bearing*.**
[04](04-expressions-and-control-flow.md): ranges "appear only in those two positions". A range
that cannot be bound, passed or returned is a special form, and Wizzy has few. Separately,
`for i in 1..0` is **unspecified** — it runs zero times (verified), and
[the run](../../generated/runs/2026-08-24-opus-5.md) records a generator guarding defensively
rather than find out. Decide the semantics and whether ranges become values.

**E6. `for` binder destructuring is specified only for `Map` — *evidence-bearing*.** It works
generally, and [the run](../../generated/runs/2026-08-24-opus-5.md) records two programs
depending on that. The spec understates what the language does, which is the safer direction
but still wrong.

**E7. Tuples have no field access — *structural*.** Destructuring only, no `.0`/`.1` "in v0.1".
The qualifier defers rather than decides. Tuples exist to serve multiple returns and map
iteration; whether that is their whole job is the question — and E5's decorate–sort–undecorate
idiom (C3) leans on tuples hard.

### Calls and resolution

**C1. UFCS and first-class function fields collide — *evidence-bearing*.**

```wzi
struct Handler { f: fn(Int) -> Int }
h.f(3)          // error[unknown-method]: no in-scope function `f` takes Handler first
let g = h.f
g(3)            // works
```

`a.f(b)` *is* `f(a, b)` ([ADR-0020](../decisions/0020-simplicity-triple.md)) and there is no
method concept to fall back to. The entry most likely to get worse rather than stay flat: v0.3
adds effect rows in function types ([ADR-0037](../decisions/0037-surface-forks.md) §4), whose
whole purpose is to make stored and returned function values idiomatic. It is rare today only
because storing functions is rare today. **Options:** dot-call prefers a function-typed field
before UFCS · a distinct call syntax through a field · keep, and make the diagnostic name the
field and suggest the binding. **Decides it:** ADR-0020's own terms — UFCS was taken because
"if two constructs are secretly one, ship one"; a field call and a UFCS call are not secretly
one.

**C2. Imports have no renaming and no glob — *structural*.** [09](09-modules.md): "no glob
imports, no renaming in v0.1." `import` binds the last path segment, so two dependencies whose
last segments collide cannot both be imported. Expires at packages — v0.3, not v0.4.

**C3. There is no way to sort by a key — *evidence-bearing, the strongest entry on the slate*.**
`ps.sort(fn(x, y) { … })` is `error[arity]`; `sort` takes a list and nothing else.
[Run finding 9](../../generated/runs/2026-08-24-opus-5.md): **both generators hit it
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
[ADR-0016](../decisions/0016-corpus-split-and-gates.md) asks for. It is the first candidate this
mechanism has produced."* [ADR-0024](../decisions/0024-derived-traits.md) derives `Ord`
structurally and forbids hand-writing it, which is right and leaves this hole. A compiler also
sorts constantly — diagnostics by span, candidates by rank, effects into the canonical order
`wzi fmt` and `wzi effects` share. **Options:** `sort_by_key(f)` (keeps the derivation, adds one
name, still cannot express descending-by-string without a reverse) · `sort_by(cmp)` (hand-written
ordering through the back door) · a `reversed` wrapper or a descending flag beside the key. **Decides
it:** the descending case, which is what rules the smallest option in or out.

### Words

**W1. Seventeen reserved words are spent or released — *structural*.** A reserved word is a name
taken from users. Each is held for one of three reasons, and only the third is open:

| Reason | Words |
| --- | --- |
| **Claimed** — an ADR will spend it | `actor`, `shared` ([0032](../decisions/0032-shared-acyclic.md)), `query` ([0035](../decisions/0035-query-fn.md)), `fip` ([0032](../decisions/0032-shared-acyclic.md), [0040](../decisions/0040-fip-compatibility.md)), `component` ([0026](../decisions/0026-interop-components.md)), `requires`, `ensures`, `spec` ([0036](../decisions/0036-verification-dial.md)) |
| **Deliberately shut** — held forever, to give a good error | `while`, `do`, `loop` ([0019](../decisions/0019-one-loop.md)), `trait`, `impl` ([0024](../decisions/0024-derived-traits.md)), `unsafe`, `extern` ([0026](../decisions/0026-interop-components.md)) |
| **Unexamined** | `where`, `defer` |

Confirm row 1 against its ADR; confirm row 2 is permanent (a permanently shut word is a fine
thing to hold — it is how `while` teaches `for`); decide row 3. `defer` is arguably shut by
[ADR-0025](../decisions/0025-resource-cleanup.md)'s scope-based cleanup and `where` by
[ADR-0024](../decisions/0024-derived-traits.md) making bounds the only trait syntax — but neither
ADR says so, so neither word is decided. E1 and E2 both bear on `while` and `loop`.

## Part E — Non-syntax, still pre-v0.4

**P1. The bootstrap subset.** Which Wizzy does the self-hosted compiler use? A decision, not a
discovery, and it sets what must be *stable* rather than merely working: generics, `resource`,
structured concurrency and effect rows each enter it or do not. Narrower means v0.4 starts sooner
and Part D costs less; wider means the compiler is a real test of the language, which is half the
point of self-hosting.

**P2. `std` cannot host a compiler yet — *evidence-bearing*.** There are 62 builtins; `std` is
`fs` (`read_text`, `write_text`, `exists`), `env`, `io.read_line`, `time`, `random`. Three gaps
are hard blockers rather than inconveniences:

| Missing | Why v0.4 needs it |
| --- | --- |
| **Directory enumeration** | `wzi build` walks `src/`. No `list_dir` exists, so a self-hosted compiler cannot find its own inputs. |
| **stderr** | `print` writes stdout only. Diagnostics must not share a stream with program output. |
| **Exit codes** | `wzi check` must fail a CI run. Wizzy cannot set one. |

They belong to [ADR-0028](../decisions/0028-stdlib-scope.md)'s outer ring under
[ADR-0030](../decisions/0030-deterministic-simulation.md)'s rule that a minting capability ships
with its simulated twin. Each carries a new effect name, which makes this syntax-adjacent too.

**P3. The gate wording.** Add syntax stability to the v0.4 entry condition beside the memory
model, with the argument this document opens on. One sentence in [ROADMAP.md](../../ROADMAP.md).

**P4. Migration mechanics, decided once.** If Part D changes anything, how does it reach existing
code? Machine-applicable fixes, `wzi fix`, a tree transform and the merge driver all exist and
have never been composed into a migration. Deciding the shape before the first one is cheaper
than during it.

## Exit gate

1. A1 and A2 are merged; `cargo test` fails on an unformattable fixture or an unparseable spec
   fence.
2. A3 has a second-model run recorded in `generated/runs/`, and its bucket-3 findings are on this
   slate or explicitly dismissed.
3. Part B is reconciled — no chapter contradicts an accepted ADR or the compiler.
4. Every entry in Parts C, D and E is an accepted ADR, including the ones decided "keep", which is
   a decision and gets a record.
5. The affected chapters are rewritten, the corpus and fixtures are canonical under `wzi fmt` at
   the frozen syntax, and **this file is deleted**.
6. [ROADMAP.md](../../ROADMAP.md)'s v0.4 gate names syntax stability (P3).

## How the sessions run

One working session per entry, not a document review. Each runs the way
[CONTRIBUTING.md](../../CONTRIBUTING.md) §4 says — *design from programs inward*:

1. **Write the program first**, both ways, before any prose. If neither version reads better, the
   answer is "keep" and the session is over.
2. **Score it against the evaluation criteria** ([vision.md](../vision.md)): human usability, AI
   usability, compiler inferability, safety, toolability, performance, complexity budget,
   composability, escape hatch. Favor deletion.
3. **Name the cost** in the units A1 and A2 produce — fixtures touched, fences touched, corpus
   lines touched.
4. **The output is an ADR**, including for "keep".

Suggested order — defects first, then what gets worse with time, then what A3 gates:

> B1 · B2 · B3 · B4 → **C3** · C1 · W1 → E3 · L1 · N5 · N1 → D1 · D2 · L3 · N2 · E5 · E6 →
> N3 · N4 · N6 · L2 · L4 · C2 · E4 · E7 → **E1 · E2** (second-model gated) → P1 · P2 · P3 · P4

C3 leads the forks because it is the only entry the evidence mechanism has actually nominated
under [ADR-0016](../decisions/0016-corpus-split-and-gates.md)'s condition. C1 and W1 follow because
both entangle with v0.3 work already scheduled. E3 and L1 are placed early despite looking
cosmetic: each argues against a shipped decision rather than filling a gap, and both want room.

# Shortcut Audit — 2026-08-26

> **Archived 2026-09-06.** A closed audit, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

A third pass over phases 0–3, hunting a different thing from the two defect audits: not
wrong answers, but **hacks, shortcuts and workarounds** — code that papers over a problem
instead of answering it. [AGENTS.md](../../../AGENTS.md) says none are tolerated, so the
question this pass asked of every suspicious line was "what is this working around?"

**Fifteen, all removed.** The tree now has no lint suppressions, no `let _ = x` discards,
and no structured data flattened into a string to be parsed back.

## The three that were doing real damage

1. **The REPL smuggled a diagnostic code through a NUL-delimited string.** Deciding
   whether an entry was an expression is a test on the diagnostic — the intent comment
   said exactly that — and the implementation glued the code to the front of the rendered
   text with `\u{0}` between them, shipped it as one `String`, and split it apart again.
   Structured data flattened and re-parsed, in a compiler whose own README says
   diagnostics are structured data first. It could not have survived a message containing
   a NUL, which a Wizzy string literal may hold. It is a `Rejection { code, text }` now.

2. **`wzi fix` wrote wreckage to the user's files and reported success.**
   `fmt::format(&patched).unwrap_or(patched)` — if the patch would not format, the
   unformatted patch went to disk with no word. The fallback is needed (a partly-fixed
   file may not parse yet, and the next round repairs it); what it also covered was a
   machine-applicable fix-it producing source the formatter refuses. The test is now
   whether the patch made things *worse* — parsed before, does not after.

   The first version of that guard was wrong, and said so immediately: it failed a run
   because `n++` was still present. `no-increment` carries a `MaybeIncorrect` fix-it,
   `fix` correctly declines to guess at it, and the file correctly still does not format.
   That distinction is a test now.

3. **`new_frame` did two jobs under one name.** A body's frame is sized by what the
   checker recorded; a compile-time expression has no locals at all. One function served
   both by falling back to zero slots when the lookup missed — the right answer for a
   default argument, and quietly the wrong one for anything else. That fallback is why a
   default argument reading a parameter surfaced as `index out of bounds` rather than a
   diagnostic. Two functions now, each saying which it is.

## One pass reading another's prose

`verify_clauses` needed to know whether any walk had erased a function value's effects —
an erasure makes the analysis an under-estimate, so `dead-effect` cannot be trusted after
one. It found out by **searching the finished diagnostics** for the code the walk pushes.
The walk records it and `check` passes it as an argument, so the dependency is in the
signature rather than in a string comparison two hundred lines away.

## Nine `let _ = x;`, every one silencing a warning rather than answering it

- **Four dead parameters**, threaded through call sites and never read: `push_body`'s
  `is_closure`, `check_value_call`'s `callee`, `call_value`'s `expr`, and a `&Lexed` that
  `effect_paths` and `skeleton` both take and neither uses. A parameter nobody reads is a
  claim about what a function needs, and it was false.
- **Two dead computations.** `type_symbol` cloned an item's doc comment to discard it a
  line later — `Symbol` has nowhere to put one — and ran the same `match def` twice for
  two halves of one answer. `missing-bound` computed a trait's name and never used it.
- **Two bindings for calls made for their effect**, which now stand as calls, and one
  `span` read from the AST and never looked at.
- **One `let _ = (StructId(0), EnumId(0))` in a test** — two values constructed and thrown
  away to keep an unused import alive. Removing it produced exactly the unused-import
  error it had been hiding.

## `#[allow]`

One, on a `fn call` with seven arguments. The lint was right: four of them are one
`Op::Call`'s payload, and one of *those* was an unnamed `(Reg, u32)`. They are an
`Invocation` now. **The tree has no lint suppressions left.**

## Two break nodes were secretly one

`SoftBreak` ended the line in either mode and did not set `must_break`, so a group holding
one could measure as fitting, be laid out flat, and break anyway — the shape of a defect
fixed hours earlier, sitting in the layout algebra as a node anyone could reach for. All
three uses happened to sit beside a hardline, so it never fired: safety by accident.

Making it say what it does made it identical to `HardLine`, once `HardLine` stopped being
able to end a line that was already ended — which nothing needed, since `Blank` is how a
doc asks for an empty line. The algebra is four orthogonal breaks now (always,
space-or-break, nothing-or-break, blank) rather than five with two overlapping.

## Prose that was not law

- **Six reserved words the compiler refuses and spec/01 never named**: `query`,
  `requires`, `ensures`, `spec`, `fip`, `component`. Someone naming a variable `spec` got
  two errors and no explanation. The lists were kept in step by whoever remembered, which
  is how they got out of step; a test compares them both ways now, verified against a
  deliberately broken spec.
- **`--allow fs.read:names.txt`** said scoped grants "need the capability runtime" and to
  grant the whole effect "for now", without naming the version that delivers one. The
  standards say an undone thing names the phase that finishes it: v0.3.
- **Two namings.** `force_break` had made `is_hard` a lie — the flag no longer meant
  "contains a hard break" — so it is `must_break`. And `FLAT_WIDTH`'s value is
  load-bearing: `usize::MAX` would overflow the i64 subtraction that measures remaining
  columns, which nothing said.
- **A user-facing message carrying twenty-two spaces** in its middle, from a string
  literal wrapped without a continuation.

## One shortcut of my own

`Statements::push_str` in the differential generator was named after the `String` method
it replaced rather than after what it does — it pushes one whole statement — so that the
call sites would not need editing. Renamed.

## Checked and found sound

Worth recording, so the next pass goes elsewhere.

- **Every production `.unwrap()`** — five outside test modules, each immediately after the
  guard that proves it: a `peek()` that returned `Some`, an arity check before
  `args.into_iter().next()`.
- **The two backends do not duplicate their builtins.** One implementation behind a `Host`
  trait both implement, with `Value`/`Heap` shared underneath. The interpreter and VM
  themselves are two implementations on purpose (ADR-0011), gated against each other.
- **`reserved()` delegates to the lexer's keyword table** rather than repeating it, which
  is why only the prose had drifted.
- **`wzi doc`'s HTML escaping**: every user-controlled interpolation goes through
  `escape()`; the only unescaped one is a compiler-owned `&'static str`.
- **The declared limits are all justified in place.** `MAX_CLAUSES` is sound-directional
  and says so — past the bound it declines to conclude, which can miss an uninhabited type
  and never reject an inhabited one. `FIX_ROUNDS` fails loudly rather than stopping quietly.
  `MAX_NESTING`, `FUEL`, `MAX_CALL_DEPTH`, `EXCERPT_WIDTH` all carry their reason.
- **`check::escape`'s conservatism** is an approximation in one direction only, with its
  cost and the reason the precise version is deferred both written down.
- **One `#[ignore]`d test**, with its reason in the attribute, run nightly in CI.
- **The entry-module fallback** (`position(|m| m.name == "main").unwrap_or(0)`) is benign:
  the public-API analysis covers every module, and a project with no `main` gets a clear
  error from `wzi run`. Verified by building one rather than by reading.

# Pre-release language cleanup handoff — 2026-09-01

> **Archived 2026-09-06.** A historical handoff, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

This is a nonnormative handoff for the cleanup discovered after
[ADR-0117](../../decisions/0117-one-spelling-per-loop-intent.md) split loop syntax by intent.

> **Acted on, 2026-09-02.** The confirmed cleanup and decisions D1 through D3 are
> settled in [ADR-0118](../../decisions/0118-unreleased-migrations-close-with-their-spelling.md)
> and implemented. This record stays as the analysis that produced them.

ADRs and the v0.1 specification remain authoritative. No design fork below is accepted
merely because it is recorded here.

## Baseline

The loop split is complete at `acc7a30` (`Split loop syntax by intent`), which is both
`main` and `origin/main` at the start of this investigation. The worktree was clean. The
implemented language has exactly these loop spellings:

```wzi
for value in values { ... }
while condition { ... }
loop { ... }
```

Condition-form `for` and bare `for` have no compatibility parser, recovery kind, rewrite,
or fix. The exact identifier `loopmap` does not occur anywhere in the repository; the loop
change was not a textual `for`-to-`loop` replacement. The committed change rebuilt the
lexer, parser, neutral loop AST, lowering, analyses, all execution backends, formatter,
formal model, documentation, examples, generated self-host sources, and problem corpus.

This follow-up exists because the same pre-release rule should be applied consistently:
[ADR-0104](../../decisions/0104-unreleased-semantics-need-no-migration-epoch.md) says an
unreleased staging implementation is not a compatibility baseline. At the same time,
invalid-current-source recovery and external protocol interoperability are not language
compatibility and must not be deleted under that slogan.

## Executive result

The audit found three real pieces of pre-release migration surface:

1. the special `opaque-keyword` naming migration;
2. the `[:]` empty-map migration production and diagnostic; and
3. the inferred last-segment binding carried through the AST for a bare import.

The first should be removed. The second should stop being a migration, with one small
teaching-diagnostic decision before implementation. The third should lose its inferred
semantic recovery regardless of whether import aliases stay mandatory; the surface rule
for aliases is a separate owner/design decision.

One additional dual spelling is deliberate rather than migratory: `Option<T>` and `T?`.
It needs an explicit decision only if the project wants one accepted spelling rather than
one canonical spelling. It cannot be deleted as a mechanical cleanup because the explicit
form currently expresses nested optionals and optional function values that suffix syntax
cannot spell unambiguously.

No lexer keyword aliases, CLI command aliases, serde field aliases, old artifact decoder,
or source compatibility mode was found. The portable artifact decoder accepts exactly
format 1.0. The remaining code named `legacy` is MCP/LSP interoperability with external
clients, not an older Wizzy language.

## Confirmed cleanup

### 1. Retire the special `opaque` migration

[ADR-0081](../../decisions/0081-opaque-types-seal-construction.md) says that identifier uses of
newly claimed `opaque` receive a migration path. That clause predates ADR-0104 and no
released Wizzy accepted the identifier spelling.

Current implementation surface:

- `crates/wizc/src/syntax/parser.rs` routes `opaque` in a name position through
  `reserved_diagnostic` and emits `opaque-keyword` with “is now” wording;
- `crates/wizc/src/explain.rs` says the compiler keeps parsing the old name for one
  migration;
- parser and lowering tests assert that special code; and
- `opaque_keyword_migration-01.wzi` is a dedicated migration fixture.

Remove the special case and let the permanent `keyword-name` recovery handle `opaque` just
like any other active keyword used where a name belongs. Keep keyword-name recovery itself:
it marks invalid current source so one typo does not erase bindings and cascade through the
file. Add a superseding/amending ADR note rather than rewriting ADR-0081's historical
decision in place.

### 2. Remove inferred import bindings from recovery

The parser currently accepts `import std.fs` without a parse diagnostic. Lowering emits
`missing-import-alias`, inserts a machine fix, and still constructs an import whose binding
is absent. `Import::bound_name()` then falls back to the path's last segment so checking and
rename behave as though the former implicit binding existed.

The compatibility-specific pieces are:

- `crates/wizc/src/syntax/parser.rs` test
  `an_import_without_as_is_left_for_the_migration_diagnostic`;
- `crates/wizc/src/lower.rs` construction of the lower-time migration diagnostic;
- `crates/wizc/src/ast.rs`'s `Option<Name>` binding and last-segment `bound_name` fallback;
- the fallback's consumers in checking and semantic rename; and
- migration claims in the module spec, foundation matrix, syntax-lock handoff, and
  `CONSIDERATIONS.md`.

Whatever surface decision is taken, an invalid import must not acquire a usable name by
secretly applying the old rule. Prefer one of these clean shapes:

- if `as` stays mandatory, require it in the import production, retain an exact
  `missing-import-alias` insertion if desired, and lower an incomplete import as marked or
  unusable rather than inventing a binding; or
- if aliases become optional, make the last-segment rule current normative semantics and
  remove the missing-alias diagnostic entirely.

The first option shows why exact recovery and compatibility are different. A parser may
recognize that a required clause is missing and offer a safe insertion without assigning
the invalid program the semantics of an older language.

### 3. End the empty-map migration epoch

`[:]` is outside the accepted language, but the parser has a dedicated branch that emits
`empty-map-literal`, consumes the complete old form, and closes it as a `MapExpr`. The spec
calls it a “former” spelling and a migration error; its explanation says it was removed.
No released compatibility client justifies that branch.

The default cleanup is to remove the migration production, explanation, fixture, and tests
and let ordinary current grammar reject the tokens. Before doing so, decide whether `[:]`
has earned a permanent targeted teaching diagnostic as a likely near miss. There is no
corpus evidence that current authors or generators write it, so deletion is the present
recommendation. If it is retained, the ADR and message must describe a permanent teaching
error, not a migration or an old Wizzy spelling.

Also audit display at the same time. Empty maps currently render as `[:]` in
`crates/wizc/src/interp/value.rs`, and VM tests pin that text. `Show` is not generally a
source round-trip format, so this is not automatically wrong, but printing a rejected
source-looking form is a real coherence choice. Either state that distinction explicitly
or choose a display that does not look like accepted literal syntax.

### 4. Remove historical wording from permanent errors

String bracket slicing remains a permanent, useful refusal because the bracket spelling
does not say whether its unit is Unicode code points or UTF-8 bytes. ADR-0104 explicitly
distinguishes this from a migration. Keep the diagnostic and the named `slice`/
`byte_slice` alternatives, but consider changing “was removed” to a present-tense current
rule. Diagnostics should teach the language in front of the user, not require its
pre-release history.

Apply the same wording audit to any diagnostic retained from items 1–3: remove “old”,
“former”, “now”, “migration”, and “was removed” unless a real released compatibility epoch
exists.

## Design decisions requiring explicit approval

### D1. Are import aliases mandatory?

This is the one immediate syntax fork. ADR-0052 says every import must write `as`; the
nonnormative Q12 in `CONSIDERATIONS.md` recommends defaulting to the last segment instead.
Neither text may be silently chosen over the other.

The checked corpus gives mixed, useful evidence:

| Corpus | Imports | Same path segment and binding | Intentional rename |
| --- | ---: | ---: | ---: |
| `examples/` | 18 | 18 | 0 |
| generated self-host rehearsal | 23 | 3 | 20 |
| valid embedded program fixtures | 80 | 72 | 8 |

The examples demonstrate the redundancy cost. The self-host rehearsal demonstrates that
aliases are genuinely useful in a compiler: `diagnostics as diag`, `lexer as lex`,
`parser as syntax`, and `checker as sema` dominate its imports. Optional aliases preserve
those useful renames, so the decision is whether the common unchanged binding must still
be written.

Do not decide this on token count alone. A superseding ADR must weigh ADR-0052's explicit
local-binding rule against the measured redundancy, type-import case rules from ADR-0093,
collision behavior, semantic rename, formatter output, and future grouped imports. The
clean implementation work in confirmed cleanup item 2 is valid under either answer.

### D2. Does optional type syntax have one accepted spelling or one canonical spelling?

ADR-0065 deliberately accepts both `Option<T>` and `T?`; the formatter writes the suffix
when it is unambiguous. This is not an unreleased compatibility path: `Option` is the real
ordinary enum name, and the explicit spelling is currently necessary for:

```wzi
Option<T?>
Option<fn(A) -> B>
```

`T??` is already the `??` token, and `fn(A) -> B?` means a function returning an optional
`B`, not an optional function. Production examples, generated problems, self-host sources,
and the Wizzy prelude currently contain no long-form `Option<...>` type; the explicit forms
are exercised only by syntax/checking fixtures and normative examples.

Choices for a future ADR are:

1. keep both accepted and keep the formatter's one canonical output;
2. add type grouping so `(T?)?` and `(fn(A) -> B)?` can become suffix-only, then decide
   whether forbidding the actual `Option<T>` name is worth a compiler exception; or
3. remove `T?` sugar and use the ordinary enum spelling everywhere.

The current recommendation is to keep ADR-0065 until real code reports a problem. If it
stays, rename the misleading fixture `legacy_option_forms-01.wzi`: these forms are legal
explicit forms, not legacy compatibility.

### D3. Is `[:]` worth a permanent teaching error, and may `Show` print it?

This is narrower than restoring the literal. `Map<K, V>()` remains the only accepted empty
map construction under every option. Approval is needed only for whether the compiler
continues to recognize the exact rejected token sequence for a curated diagnostic, and
whether runtime display may use the same text. The evidence presently favors deleting the
special parser branch and treating display separately.

## Syntax pressure that is real but not ready for a change

The graded 36-problem catalogue currently carries four executable `kind: syntax`
findings. They must remain visible, but they are not automatic feature requests:

- `counting_bits`: exclusivity requires a temporary before
  `counts.push(counts[index])`. This is a safety/evaluation-order question, not a spelling
  alias; do not weaken exclusivity for concision.
- `counting_bits`: named bitwise functions read worse than `&`/shifts. ADR-0056 closed the
  punctuation ledger because `&`, `|`, and `>>` already have conflicts. One algorithm is
  evidence to retain, not yet evidence for a second operator system.
- `sliding_window_maximum`: a conditional deque drain is five lines because peek returns
  `Option` and discarded pop results are errors. The executable premise checks for an
  absent `pop_back_while`; this points first to an evidence-gated library operation, not
  `while let` syntax.
- `validate_bst`: comparisons do not chain. ADR-0094 deliberately retained
  `lo < x && x < hi`; one record has not overturned that choice.

`if let`/`while let` remains a separate evidence-gated question in ADR-0061 and ADR-0117.
The channel-drain rehearsal and the deque-drain catalogue entry are worth watching as two
independent pressures, but neither authorizes adding pattern-driven repetition now.

Two nonnormative questions should not be promoted without their ADR revisit evidence:

- `and`/`or` versus `&&`/`||` (Q13) was decided by ADR-0054, whose revisit condition is
  not met; and
- grouped/selective imports become live only when real import blocks demonstrate the
  noise described by ADR-0052/ADR-0093.

## Recovery and interoperability that should stay

Do not remove these while cleaning migration code:

- malformed current `while {}` and `loop condition {}` diagnostics;
- general keyword-as-name recovery;
- the `else`-on-its-own-line structural read and exact whitespace fix;
- raw-prefix gap, escaped quote in interpolation, unparsed-hole, nesting-limit, and other
  marked-current-source recovery;
- permanent teaching errors for foreign/shut syntax such as `::`, semicolons, `++`,
  `--`, block comments, `do`, `where`, `defer`, `trait`, `impl`, and `unsafe`;
- canonical naming diagnostics and project-wide semantic rename;
- both leading and trailing line-continuation layouts, which ADR-0053/ADR-0096 accept on
  current ergonomics evidence while the formatter writes one layout; and
- LSP capability negotiation, deprecated `rootPath`/`rootUri` inputs, and the MCP legacy
  initialization era. These are compatibility with external editor and agent protocols,
  explicitly defended by ADR-0109, ADR-0110, and ADR-0113. Removing them needs client
  support evidence and a protocol sunset decision, not the absence of Wizzy applications.

The naming repair machinery is also not a compatibility parser. Noncanonical identifiers
are invalid current source, and semantic rename is the safe answer to that current error.

## Implementation order for the later session

1. Read ADR-0063 and ADR-0104 in full, then the governing ADR for each item.
2. Obtain decisions D1–D3. D1 affects import grammar; D2 may remain closed; D3 affects the
   size of the empty-map deletion.
3. Add a superseding ADR that applies ADR-0104 consistently to the unreleased import,
   opaque, and empty-map migration clauses. Do not rewrite accepted ADR history.
4. Remove `opaque-keyword` and prove generic keyword recovery produces one useful error
   without cascades.
5. Rebuild import parsing/lowering/AST/checking/rename according to D1. Prove an incomplete
   import never gains an invented binding.
6. Remove or reclassify `[:]` according to D3, including its explanation, fixtures, and
   display decision.
7. Reconcile the spec, foundation matrix, decision index/edges, `CONSIDERATIONS.md`, and
   current handoffs. Historical research may retain old evidence with a clear supersession
   note; it must not present old behavior as current law.
8. Re-run the repository-wide string audit for `migration`, `legacy`, `old`, `former`,
   `removed`, `missing-import-alias`, `opaque-keyword`, `empty-map-literal`, and
   `legacy_option_forms`. Classify every remaining match rather than blindly replacing it.
9. Run formatter/corpus/backend/rename/fix-it/explanation/spec-link tests targeted to the
   changed surfaces, then the mandatory full gate:

   ```text
   cargo fmt --all
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```

10. Confirm `git diff --check`, a clean worktree, the intended commit only, and successful
    push/readback before calling the cleanup complete.

## Adversarial checks required

- Bare imports with LF, CRLF, trailing comments, EOF, a missing binding after `as`, a type
  path, a module path, collisions, and canonical/noncanonical binding case.
- Rename/definition/hover/completion behavior on valid imports and on every incomplete
  import prefix; no fallback name may leak from the latter.
- `opaque` used as a parameter, local, field, type parameter, module path segment, and
  valid modifier; only invalid name positions use generic recovery.
- `[:]` at expression start, nested in a call/list/map/interpolation, split across lines,
  and followed by valid statements; removing the special branch must not create a cascade
  or swallow the following program.
- String bracket access versus bracket slice, including computed ranges and byte/code-point
  alternatives, so a wording cleanup does not weaken the unit-safety rule.
- Formatter idempotence and syntax-shape preservation for explicit/suffix optional types,
  comments inside `Option<...>`, nested optionals, and optional function values if D2 is
  revisited.
- Full examples, all generated problems, the generated self-host rehearsal, both reference
  execution backends, native differential tests, LSP, MCP, portable artifacts, and docs.

## Completion boundary

This handoff itself authorizes no syntax change. The later work is complete only when the
chosen law has a superseding ADR, the implementation has no obsolete semantic fallback,
all current docs and corpora demonstrate only that law, historical records are clearly
marked, every targeted adversarial test exists, all repository gates pass, and the final
commit is pushed with a clean worktree.

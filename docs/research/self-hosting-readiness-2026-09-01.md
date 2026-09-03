# Self-hosting readiness and the v0.4 boundary — 2026-09-01

Evidence for the decision at the boundary between the current Rust implementation and the
v0.4 Wizzy-in-Wizzy compiler. This audit starts at `0b8b7ed`, the committed Batch 1 head.
ADRs and the normative spec remain authoritative; this report records implementation
evidence and recommends when the ROADMAP gate should be considered held.

> **Superseded in part, 2026-09-02.** The deferred-drop finding below was acted on:
> task retirement no longer drains its remaining queue in one step, and the repair is
> described in `ROADMAP.md` under the memory engine. Everything else here stands as the
> record of its checkpoint, including a recommendation that still holds for the other
> reasons it gives.

## Recommendation

**Do not start the real v0.4 self-hosted compiler yet.** The bootstrap slice is ready: its
primitives are complete, the rehearsal now uses them directly, hostile input is refused
without killing its host, and no missing primitive or backend divergence remains. The
repository-wide entry gate is not held. Syntax changed after the declared freeze and most
recently on 2026-08-31, no later full version exists over which stability can be observed,
and the current task-finalization drop path does not yet implement ADR-0018's budgeted
deferred-free requirement.

Use v0.3 as the proving version. Keep `generated/selfhost/` as an executable rehearsal
through that work, but do not turn it into the bootstrap artifact until the deferred-drop
implementation conforms to the memory decision and v0.3's exit gate is held without a
later syntax or memory-model reopening. That preserves momentum and catches friction
without freezing a compiler while its source language and package boundary are still
moving.

The tradeoff is time: waiting defers the A-builds-B-builds-C reproducibility proof even
though writing compiler-shaped Wizzy is now clean. Starting now would instead pay for
changes twice. v0.3 still introduces capability values and attenuation at the process
boundary, derived package manifests and self-packaging, effect rows in stored function
types, and the package/module boundary. Its remaining surface also includes actors and
tagged strings. Those touch a self-hosted compiler's entry point, project loader, parser,
AST, type representation, checker, and package driver.

## Primitive boundary

The primitive law did not diverge.

- `code_point`, `character`, and every `checked_` numeric operation are implemented once in
  `interp::Host::builtin`. The tree walker calls it directly and the VM delegates builtin
  calls to the same host implementation.
- Native regions do not duplicate the `Option`-producing checked family. A checked builtin
  exits to the VM and reaches that shared implementation. This is the correct semantic
  boundary absent evidence that such a call is hot. Native trapping arithmetic retains its
  required pointwise Cranelift lowering, including overflow, zero, and `Int.min / -1`
  traps and the valid `Int.min % -1 == 0` case.
- ADR-0021 excludes calls from compile-time expressions, so neither `checked_` nor
  character conversion is a compile-time surface. Literal arithmetic and constructors are
  compile-time expressions; the VM and tree walker evaluate them independently and are
  differential-tested at the integer boundaries. No new constant-evaluation exception was
  introduced.

The evidence covers the complete requested boundary set:

| Surface | Evidence |
| --- | --- |
| empty and multi-character `code_point` inputs | `code_point_needs_exactly_one_character` compares both panic reports |
| scalar zero, surrogate endpoints and neighbours, negative, `0x10FFFF`, and above range | `character_and_code_point_agree` runs the fixture through both backends |
| all checked integer sign combinations and boundaries | `checked_integer_arithmetic_matches_64_bit_boundary_operations` compares a 9×9 value matrix plus shift boundaries with Rust's 64-bit operations |
| named overflow/zero adversaries | `checked_arithmetic_agrees` and the rehearsal evaluator cover `Int.max + 1`, `Int.min - 1`, `Int.min * -1`, `Int.min / -1`, both zero divisors, `Int.min` negation, and `Int.min % -1` |
| compile-time trapping arithmetic | `compile_time_integer_arithmetic_agrees_at_boundaries` compares successful edges and exact failures on both evaluators |
| native trapping arithmetic | `native_integer_edges_agree_with_the_vm` forces complete native lowering across every named trap and valid division/remainder sign case, beside the region, recursion, and fallback differential probes |

No arithmetic or conversion edit to `native.rs` is justified by that evidence. Duplicating
the checked builtin law there would increase semantic surface without closing a defect.
The new checked-primitive and character fixtures preserve exact output and memory-counter
parity under native-with-fallback and VM, while the native integer-edge fixture compares
the complete native region with the VM. This audit makes no new timing or memory-profile
claim.

## Rehearsal result

At this Batch 2 checkpoint, the rehearsal had moved from the recorded 2,213 lines over
nine source modules plus its test module, with 44 tests, to 2,360 lines with 47 tests.

The net growth is hostile-input evidence, not retained workaround:

- The evaluator's 45-line hand-written `checked_add`/`checked_sub`/`checked_mul`/
  `checked_div`/`checked_neg` block is deleted. The two sentinel declarations, their
  explanatory comment, and the manual `Int.min % -1` case are gone too: 55 net production
  lines removed. Arithmetic call sites now use `a.checked_add(b)` and the rest of the
  complete primitive family.
- All 32 pre-existing triple-quoted embedded-source blocks now use `raw`; 129 doubled
  `{{`/`}}` sequences disappeared. The rehearsal contains no remaining doubled-brace
  escape or non-raw embedded-source opener.
- The lexer now decodes `\u{...}` with `code_point`, checked accumulation, and `character`.
  Scalar endpoints decode, while surrogates, values above `0x10FFFF`, bad digits, and more
  than six digits become lexical diagnostics.
- The parser owns a 256-level syntax budget and refuses pathological nesting before the
  normative 4,000-guest-frame runtime limit.
- Three tests were added: valid Unicode scalar decoding, hostile Unicode escape
  diagnostics, and pathological nesting. The existing arithmetic-hostility test was
  extended across every named integer edge. All 47 tests pass on both backends.

The source grew by 147 lines overall because Unicode escape decoding, the explicit parser
budget, and their adversarial tests are real compiler behavior. Searches find no local
checked-arithmetic helper, `int_max`/`int_min` guard, or doubled-brace fixture pattern. No
missing bootstrap primitive is indicated.

The normative wording in [07 — Errors](../spec/07-errors.md) already states the exact
4,000-frame value, backend equality, fixed-limit rule, and parser responsibility. It needs
no amendment.

## Stability evidence

The phase-3.5 freeze was decided on 2026-08-25 and consolidated on 2026-08-26. Four
accepted surface changes followed across 2026-08-29 through 2026-08-31:

1. [ADR-0091](../decisions/0091-raw-strings-are-a-word-prefix.md) added the `raw` prefix.
2. [ADR-0093](../decisions/0093-an-import-may-name-a-type.md) changed what an import may
   bind and which variants its spelling makes available.
3. [ADR-0096](../decisions/0096-a-leading-operator-continues-its-line.md) widened newline
   continuation and changed canonical operator layout.
4. [ADR-0117](../decisions/0117-one-spelling-per-loop-intent.md) replaced one `for`
   spelling with `for`, `while`, and `loop` by intent.

The last change landed only about an hour before the audited Batch 1 head. ADR-0108's
conditional grouping changed formatting but not syntax or meaning, so it is not inflated
into this count. ADR-0104 separately records that the repository remains unreleased, and
the repository has no release tags. Therefore “stable through one full version” cannot be
claimed from elapsed days or passing tests.

The memory side is not implementation-ready. ADR-0018 requires large drops to use a
budgeted deferred-free queue, and [the memory design](../design/memory.md) says that queue
is drained by budget per scheduler tick. `TaskContext::finish` in
`crates/wizc/src/interp/heap.rs` instead drains every remaining chunk synchronously. A
concurrent memory audit made the unbounded phase measurable, but no new instrumentation or
source-bound profile record from that work is retained. The implementation mismatch is
visible directly in current source and must be closed at the memory-engine boundary before
a full-version stability interval can begin; it is not an accepted alternate policy.

## Proposed ROADMAP status

The gate wording itself is correct and should stay. The maintainer should decide whether
to add this status sentence immediately after the v0.4 self-hosting gate; this report does
not edit `ROADMAP.md`:

> **Current entry status (2026-09-01): bootstrap-ready, gate not held.** Bootstrap
> primitives and the rehearsal are ready, but deferred task-finalization drop work does not
> yet satisfy ADR-0018, ADR-0117 changed syntax on 2026-08-31, and no subsequent full
> version has observed both boundaries unchanged. Close the memory implementation gap,
> treat v0.3 as the proving version, and start the real self-hosted compiler only after that
> version exits without reopening either boundary.

## What remains

Before the real compiler starts:

1. Replace the unbounded task-finalization sweep with an ADR-0018-conforming bounded
   retirement mechanism and retain its deep-drop evidence.
2. Hold the v0.3 package/capability exit gate end to end.
3. Complete one full version without a syntax or memory-model change; reset that proving
   interval if an accepted record reopens either boundary.
4. Re-run this rehearsal and its both-backend hostile-input gate at that boundary.
5. Apply ADR-0062's accepted bootstrap subset. Widen it only if concurrency and effect
   rows satisfy that record's revisit evidence, through a superseding ADR.
6. Then begin the real lexer → parser → full compiler and the A/B/C reproducibility proof.

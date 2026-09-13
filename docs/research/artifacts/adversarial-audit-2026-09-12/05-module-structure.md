# 05. Module size and structure

Severity: medium. This is a trend finding rather than a defect. It is recorded
because `AGENTS.md` asks for "small modules, flat hierarchies", and this change
moved the codebase further from that in a way that is now worth a decision rather
than another increment.

## Measurement

Source modules over 2,000 lines, test-only files excluded:

| Lines | Module | This change |
| --- | --- | --- |
| 10,825 | `crates/wizc/src/native.rs` | unchanged |
| 7,589 | `crates/wzi/src/lsp.rs` | +3,736 / -1,012 |
| 5,147 | `crates/wizc/src/vm/exec.rs` | unchanged |
| 3,689 | `crates/wizc/src/api/projection.rs` | new |
| 3,601 | `crates/wizc/src/api/rename.rs` | +2,776 / -843 |
| 3,547 | `crates/wizc/src/check/world.rs` | +2,052 / -738 |
| 2,880 | `crates/wzi/src/queries.rs` | +1,361 / -286 |
| 2,866 | `crates/wzi/src/mcp.rs` | +1,223 / -115 |
| 2,733 | `crates/wizc/src/check/determinism/storage.rs` | new |
| 2,432 | `crates/wzi/src/main.rs` | +799 / -366 |

Fourteen source modules now exceed 2,000 lines. The two largest predate this
change and are not its responsibility. Four of the top ten are new or roughly
doubled here.

## Why size is the symptom and not the finding

`api/projection.rs` is the clearest case. It holds 123 functions, a single
`impl Session` beginning at line 2607, and about 900 lines of accounting helpers
after it. Those helpers are the subject of
[packet 03](03-accounting-vocabulary.md): they are duplicated into
`api/rename.rs`, `api/sarif.rs`, `inventory.rs` and `check/hole_fits.rs`.

That is the actual relationship worth naming. The modules are large **because**
each one carries its own private copy of a vocabulary that should be shared. Size
is what the duplication looks like from a distance. Fixing packet 03 removes
roughly 900 lines from `projection.rs` and comparable amounts from the others,
without anybody performing a split for its own sake.

So: do packet 03 first, then re-measure. Splitting these files before unifying
the vocabulary would multiply the copies rather than reduce them.

## What still deserves a decision afterward

Two things will not be fixed by packet 03.

- **`crates/wzi/src/lsp.rs` at 7,589 lines.** It grew by 3,736 lines here. A
  language server has natural seams (lifecycle and initialization, request
  dispatch, each feature's handler, cancellation) and none of them are currently
  module boundaries. This is the single largest concentration of new code in the
  change and the one with the least structure imposed on it.
- **`crates/wizc/src/check/determinism/storage.rs` at 2,733 lines.** It is new,
  it is the storage layer behind the two failing tests in
  [packet 01](01-gate-failures.md), and it already contains one piece of dead
  code. A storage arena with an environment/binding/path/value vocabulary has
  obvious internal seams.

## What to do

1. Complete packet 03. Re-measure before planning any split.
2. Then treat `lsp.rs` as its own task, with a stated seam, rather than as part
   of a feature change. A split folded into a feature commit makes both
   unreviewable.
3. Do not split `native.rs` or `vm/exec.rs` as part of this work. They are
   untouched here and belong to a separate decision.

Acceptance: no module grows further in this task; `projection.rs` shrinks as a
consequence of packet 03; `lsp.rs` has a recorded plan even if the split has not
happened.

## Counterpoint recorded

Large modules in a compiler are not automatically wrong, and this codebase keeps
flat hierarchies deliberately, which is itself one of the stated preferences.
`AGENTS.md` also warns against premature abstraction, and splitting a file into
six modules that all import each other's internals would satisfy the letter of
"small modules" while making the code harder to follow. The recommendation above
is therefore ordered: remove the duplication first, and only then ask whether
what remains is too big. If after packet 03 `projection.rs` is 2,700 focused
lines with one clear subject, that may simply be the right size and no further
action is needed.

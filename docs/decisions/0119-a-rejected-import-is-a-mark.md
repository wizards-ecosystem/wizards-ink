# ADR-0119: A Rejected Import Is a Mark

- Status: accepted
- Date: 2026-09-02
- Amends: [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md)
- Extends: [ADR-0029](0029-marked-core.md)
- Superseded in part by: [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) (the bare-import clause retires because the form becomes
  valid)

## Problem

[ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md) removed the fallback
that gave a bare `import std.fs` a binding from its last path segment. The reasoning was
right: that fallback *was* the removed implicit-binding rule, still running under another
name, so a rejected program kept resolving as though the old language were in force.

Removing it cost more than it was meant to. A bare import binds nothing, so every use of
`fs` in the file becomes its own `unknown-name`, and hover, completion, and go-to-definition
stop answering through it. That import exists for as long as it takes to type ` as fs`,
and for those seconds the file goes dark. Deleting an `as` clause from a working file has
the same effect.

That contradicts two things this project already decided.
[ADR-0029](0029-marked-core.md) adopts the marked-calculus principle that errors are marks
rather than walls, and [`crates/wizc/tests/resilience.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/resilience.rs) exists to enforce that "a broken
file is still a file the compiler has answers about". The same file already applies the
principle twice, for reserved words and for patterns whose value is marked, and its own
comment states the rule: reporting the refusal and then `cannot find x` about `x` is a
cascade about a mistake nobody made. Imports were the case that was missed.

## Decision

**A rejected import is a mark. It answers questions and binds nothing.**

The name it answers under is **the compiler's own machine-applicable insertion**, read back
from the same fix-it that `missing-import-alias` already offers and `wzi fix` already
writes. That is what makes this recovery rather than a reinstatement of the old rule: it
tracks the fix-it, so if the insertion ever changes, the recovery changes with it, whereas
the implicit-binding rule would not. ADR-0118 already conceded the ground this stands on:
an accurate fix-it is not a compatibility promise.

The layers separate:

- **Resolution and queries answer.** Names, members, types, hover, completion, and
  definition behave as they will once the fix is applied. When the path itself is the
  mistake, the name still absorbs its uses rather than repeating the failure on every line.
- **Effects and authority answer.** `wzi effects` and `wzi capabilities` report the same
  sets before and after the fix. A vanished import changes what a program appears able to
  do, and ADR-0029 requires those queries to answer.
- **Nothing that edits code sees it.** `Import::bound_name()` still returns `None`, which
  is what rename keys on, so no edit can be produced against a name nobody wrote. A marked
  name is not a binding for collision purposes either.
- **Nothing runs.** [ADR-0100](0100-only-bound-clean-programs-execute.md) already refuses
  to execute a program with errors, and the import error is one.

The law, stated once:

> For a source whose only error is `missing-import-alias`, every compiler query answers
> exactly as it would for that source with the fix-it applied, and the source is still
> rejected.

The diagnostic does not change. There is still one error, with one machine-applicable
insertion, and nothing in it explains the recovery: a diagnostic teaches the language, not
the compiler's internals. The only observable difference is that the cascade is gone.

This applies to every way an import can fail, not only a missing `as`. An unknown module
and an unknown type mark their names too, so `import std.nope as nope` also reports once
instead of once per use.

## Rationale

The alternative was to leave it, on the grounds that ADR-0118 is right about the law. But
ADR-0118 is about what a program *means*, and this is about what the compiler *says*.
Conflating them is what produced a compiler that refuses to use a name it is simultaneously
promising to insert.

Prior art splits, and the split is instructive. rustc invents a binding to `Res::Err` and
gets silence but no completion. rust-analyzer invents nothing and gets neither; a
half-typed `use foo as ` is dead until it is finished. go/types manufactures a whole fake
package and then suppresses every later failure through it, which is maximum resilience and
zero diagnostic value. Roslyn refuses to guess a name at all, but Roslyn is not in the same
position: in C# there is nothing to guess from. Wizzy is in Clang's typo-correction case,
where the compiler is confident enough about the fix to emit both the suggestion and an AST
that reflects it, and Clang keeps the reference to the invalid declaration precisely so
tools can still navigate.

What none of them carries is the pairing this decision uses: the mark and the module it
would have reached, kept together, so the answer is available and the binding still is not.

The counter-argument is real and should be recorded rather than won. `MachineApplicable`
is a claim about text, not intent. In the self-hosting rehearsal, 20 of 23 imports are
deliberate renames, so in compiler-shaped code the inserted name is usually not the one the
author is about to write. For the seconds between `import std.fs` and ` as f`, the file
resolves a name that will never exist. [ADR-0102](0102-editor-buffers-are-program-inputs.md)
warns about exactly this: the danger is answers that stay plausible. Two things bound the
damage. The program is rejected throughout, so nothing is built or run on the strength of
the guess; and no operation that changes code can act on it, which is why the rename refusal
is part of this decision rather than a follow-up to it.

## Revisit if

- Rename, or any other code-changing operation, is found acting on a marked name. That is
  not a bug to fix in place; it means the layering this decision depends on did not hold,
  and the recovery should be narrowed to resolution only.
- Editors report confusion traceable to the guessed name, rather than to the diagnostic.
  The fallback position is to keep the mark and drop the module, which ends the cascade
  without answering members.
- The fix-it for a missing `as` stops being a single obvious insertion, for instance if it
  starts avoiding collisions. Recovery follows the fix-it, so a fix-it with choices means
  recovery has choices, and this decision does not license making them.

**Status, 2026-09-06.** The promised query comparison is the test
`a_rejected_import_answers_every_query_like_the_fixed_one` in [`crates/wizc/tests/imports.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/imports.rs):
hover, definition, allowed effects, the effect tree and the capability manifest of a program
with a bare import must equal those of the same program with the alias written. Its first
run found the manifest carrying a "does not check" caveat for the mark, which the
implementation then dropped: a rejected import leaves the inference complete, exactly as a
wrong `uses` clause does.

**Status, 2026-10-17.** The bare form is valid under ADR-0136, so the comparison is now
`an_implicit_binding_answers_every_query_like_a_written_one` with the premise inverted: an
implicit binding answers every query like a written one. A rejected import is one whose
path does not resolve, and its mark covers the value and type namespaces alike
([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md)).

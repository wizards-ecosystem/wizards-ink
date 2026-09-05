# ADR-0063: A Breaking Change Ships a Fix or an Error

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0016](0016-corpus-split-and-gates.md)
- Amended by: [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)
- Extended by: [ADR-0126](0126-stability-is-earned-in-stages.md) (the declared Foundation Baseline and a language level are the
  freeze point; the one-full-version entry rule is replaced)

## Problem

Machine-applicable fixes, `wzi fix`, a lossless tree transform and a merge driver all
exist, and none has ever been composed into a migration. Deciding the shape before the first
one is cheaper than during it.

The syntax decisions taken alongside this record make the question concrete rather than
hypothetical, and they sort into three classes:

- **Widenings**, which break nothing: `try` precedence, `Never` expressions, `?.`
  continuation, trailing dots, `"""`, `Range` values, bare variants, struct shorthand,
  pattern parameters, `sort_by_key`.
- **Mechanical breaks**, where a fix exists: `import std.io` gains `as io`
  ([ADR-0052](0052-imports-name-their-binding.md)); non-canonical names are renamed
  ([ADR-0055](0055-naming-is-checked.md)).
- **Semantic breaks with no safe automatic fix**: `String.len()` moves from bytes to
  characters and `s[a..b]` is removed ([ADR-0057](0057-strings-count-characters.md)). A
  rewrite tool cannot know which call site meant bytes.

The third class is the one that needs a rule. Silently changing what those call sites
compute would be the worst available outcome: the program keeps compiling and quietly does
something else.

## Decision

**Every breaking change ships either a machine-applicable fix or a compile error that names
the change. A change that can do neither does not ship.**

- Fixes are carried by the diagnostic, as they are today, and applied by `wzi fix`. No new
  command.
- Where no safe fix exists, the old spelling becomes an **error** for one version, whose
  message names the change and the available replacements, so a human decides each site.
  This applies when an older accepted release exposed that spelling and behavior;
  [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) clarifies that an
  unreleased staging implementation does not create a migration epoch.
- **A silent semantic change is forbidden.** A construct may not keep compiling while
  computing something different.
- Fixes may span files. An [ADR-0055](0055-naming-is-checked.md) rename must reach call
  sites in other modules, which today's per-file fix-it machinery cannot express; extending
  it is part of delivering that change.
- **ROADMAP's v0.4 entry condition gains syntax stability** beside the memory model. The
  argument is the one that opened this phase: a compiler written on shifting syntax gets
  rewritten, and bootstrapping makes every later change a two-stage migration of an artifact
  written in the thing being changed.

## Rationale

The rule is the project's own absolute applied to migration: *fix root causes, fail
clearly*. An unfixable change that fails loudly is a change; an unfixable change that
succeeds quietly is a defect distributed to every user at once.

A dedicated `wzi migrate <version>` command was the main alternative. It would give clearer
intent, a natural place to stage multi-step changes, and somewhere to refuse a dirty tree.
It was refused because it is a second tool doing what `wzi fix` does, and the staging it
enables is not needed while migrations are single-step. It remains the right answer if a
migration ever needs ordering between its own steps.

Doing nothing beyond fix-its — handling the unfixable class in release notes — was refused
outright. Release notes are not a mechanism; they are a hope.

Making the old spelling an error for one version rather than forever is what keeps the rule
affordable. The error is a migration aid, not a permanent part of the language, and it
retires once the version that carries it has passed — the same lifecycle a deprecated
spelling has elsewhere, with a compiler that refuses instead of warning because
[ADR-0047](0047-diagnostics-are-answerable.md) leaves no way to acknowledge a warning.

## Revisit if

A migration is needed whose steps depend on each other — where applying fix B before fix A
produces wrong code. That is the trigger for `wzi migrate`, because ordering is the one
thing `wzi fix` has no way to express.

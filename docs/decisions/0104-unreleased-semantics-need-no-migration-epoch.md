# ADR-0104: Unreleased Semantics Need No Migration Epoch

- Status: accepted
- Date: 2026-08-30
- Amends: [ADR-0057](0057-strings-count-characters.md),
  [ADR-0063](0063-migration-mechanics.md)
- Extended by: [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md)
  (the `opaque`, bare-import, and `[:]` clauses)
- Extended by: [ADR-0126](0126-stability-is-earned-in-stages.md) (a declared internal language level joins the baseline creators)

- Amended by: [ADR-0160](0160-private-progress-snapshots-preserve-incubation.md)
  (private source-and-evidence progress snapshots do not create a compatibility baseline)

## Problem

ADR-0057 assigned `String.len()` character-count semantics but the checker rejected every
call for a one-release migration. The generated prelude inventory simultaneously
advertised `fn len(String) -> Int` as allowed. This made the language's declared primitive
uncallable and left no version in which the v0.1 string API was internally consistent.

The transition protected programs that had observed an older byte-count meaning. There
are no such compatibility clients: the repository has no release tags, no published
toolchain, and no versioned acceptance program using byte-semantic `String.len()`. The old
behavior existed only in an unreleased stage-0 implementation.

Keeping a migration error until an unspecified future release would invert ADR-0063: the
compatibility mechanism itself would become permanent surface despite having no compatible
program to protect.

## Decision

**A migration epoch is required only when an older accepted release exposed the changed
spelling. An unreleased implementation is not a compatibility baseline.** A tag, published
artifact, or explicitly versioned acceptance corpus can establish that baseline; an
intermediate compiler commit cannot.

The ADR-0057 transition therefore closes now:

- `len(String)` is callable in prefix and UFCS form. It counts Unicode code points and is
  O(n). It agrees with `text.chars().len()` for every string.
- `byte_count(String)` remains the explicit O(1) UTF-8 byte count.
- String brackets remain unavailable. A range in brackets receives the permanent
  `no-string-slice` diagnostic naming `slice(range)` and `byte_slice(range)`, rather than a
  migration code with an unbounded lifetime.

This does not weaken ADR-0063 for a released language. Once a spelling and its behavior
cross a compatibility baseline, a semantic change still ships a fix or a bounded error
transition and never silently reinterprets existing source.

## Rationale

Compatibility is a relation between observable versions, not between every internal
revision. Treating every pre-release implementation mistake as released semantics would
force migrations for code no user could have obtained and prevent the first release from
ever presenting one coherent language.

The old byte meaning is still available under the unambiguous name `byte_count`; the new
meaning is already implemented identically by both execution backends. Enabling the
declared primitive removes a checker-only exception rather than adding a second runtime
path.

Keeping a permanent teaching diagnostic for bracket slicing is different from keeping a
migration. The bracket construct is outside the language and its unit ambiguity remains a
useful error explanation; it makes no claim that callers are passing through a release
epoch.

## Revisit if

Evidence appears that a distributed Wizzy artifact accepted byte-count `String.len()`.
That artifact defines a real compatibility baseline and requires an explicit edition or
versioned migration plan; it does not justify silently changing that artifact's programs.

# ADR-0118: Unreleased Migrations Close With Their Spelling

- Status: accepted
- Date: 2026-09-02
- Amends: [ADR-0081](0081-opaque-types-seal-construction.md),
  [ADR-0052](0052-imports-name-their-binding.md)
- Extends: [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)
- Amended by: [ADR-0119](0119-a-rejected-import-is-a-mark.md) (a rejected import still
  answers queries)
- Amended by: [ADR-0217](0217-a-package-names-its-language-level-and-a-minimum-toolchain.md) (a targeted
  error under ADR-0126's law 2 names the level and the change)
- Superseded in part by: [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) (the bare-import clause retires because the form becomes
  valid)

## Problem

[ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) settled that a migration
epoch is required only when an older accepted release exposed the changed spelling, and it
closed the `String.len()` transition on that basis. It closed one transition. Three others
were written before it and still stand:

1. **`opaque` as an identifier.** ADR-0081 promised a migration path for code using
   `opaque` as a name. The parser routes it through a dedicated `opaque-keyword`
   diagnostic saying the word "is now" a keyword, `wzi explain` says the compiler keeps
   parsing the old name for one migration, and a fixture exists to pin that.
2. **`import path` without `as`.** The parser accepts it, lowering reports
   `missing-import-alias` and offers a fix, and then builds an import whose binding is
   absent. `Import::bound_name()` falls back to the path's last segment, so checking and
   rename proceed as though the removed implicit-binding rule were still in force.
3. **`[:]` as an empty map literal.** The parser has a branch that recognizes the exact
   token sequence, reports `empty-map-literal`, consumes it, and closes it as a map
   expression, with a spec entry calling it a "former" spelling.

None of the three protects a program anyone could have written against a released Wizzy,
because there is no released Wizzy. The second is worse than redundant: a program the
compiler has already rejected still acquires a usable binding, so an invalid import is
quietly given the semantics of an older language rather than no semantics at all.

Two adjacent questions were reachable from the same work and must not be answered by
accident. Whether `as` should stay mandatory, and whether `Option<T>` and `T?` should both
remain accepted, are surface-language forks with their own evidence. Deleting compatibility
machinery must not decide either one by which code happens to be easiest to remove.

## Decision

**A migration clause written before a release closes with the spelling that motivated it.**
Concretely:

- The `opaque-keyword` migration is retired. `opaque` in a name position takes the
  permanent keyword-name recovery every other active keyword takes. That recovery stays:
  it marks invalid source so one misplaced keyword does not erase a binding and cascade
  through the file. It is recovery, not compatibility, and it says nothing about an older
  language.
- **An invalid import never acquires a binding.** `as` remains required, per ADR-0052. The
  compiler still reports the missing clause and offers an exact insertion, because an
  accurate fix-it is not a compatibility promise. Lowering leaves the import unusable
  instead of inventing a name from the last path segment.
- The `[:]` production is removed, and what replaces it is recovery rather than a second
  migration. Deleting the branch outright was tried first and is not acceptable: `[:]`
  then raises an absent expression at the colon, at the value, and at the close, so one
  mistake becomes three errors. The parser instead reports `map-entry-needs-a-key` once
  and recovers to the bracket. That rule is about map literals, not about an older Wizzy:
  it says the same thing for `[: 1]`, and it names `Map<K, V>()` because that is how an
  empty map is written now, not because something else used to be. `[:]` itself has no
  corpus evidence as a near miss; nothing in the examples, the graded catalogue, the
  rehearsal, or the fixtures wrote it except the migration fixture.
- **`Show` keeps printing an empty map as `[:]`.** `Show` is not a source round-trip
  format, and `[:]` is the degenerate case of the `["a": 1]` rendering that Wizzy does
  accept, so changing it would make the empty map the one map that does not look like a
  map. The spec states that distinction where the rendering is defined, rather than
  leaving a reader to infer that a printed form is a writable one.
- Diagnostics retained from any of the above drop "old", "former", "now", "migration", and
  "was removed". A diagnostic teaches the language in front of the reader; it does not
  require that language's pre-release history. The permanent `no-string-slice` refusal is
  the model: it names `slice(range)` and `byte_slice(range)` because a bracket does not say
  whether its unit is a code point or a byte, which is a current rule and not an epoch.

**Two surface forks stay where they are, deliberately, with their evidence recorded.**

**Import aliases stay mandatory (ADR-0052 stands).** The measured redundancy is real and
one-sided across corpora:

| Corpus | Imports | Binding repeats the last path segment | Deliberate rename |
| --- | ---: | ---: | ---: |
| `examples/` | 18 | 18 | 0 |
| self-hosting rehearsal | 23 | 3 | 20 |
| valid embedded fixtures | 80 | 72 | 8 |

Module imports only: an [ADR-0093](0093-an-import-may-name-a-type.md) type import always
repeats its last segment and is excluded. Application code writes the name twice every
time; compiler-shaped code renames most module imports. Optional aliases would keep the
renames and drop the repetition. That is not taken here because the evidence points at cost, not at harm: no
program was unwritable and no diagnostic was wrong. Changing import grammar touches
parsing, lowering, the AST, checking, semantic rename, collision behavior, and
[ADR-0093](0093-an-import-may-name-a-type.md)'s type-import case rule at once, in the
version whose stability the v0.4 entry gate is measuring.

**Both optional spellings stay accepted (ADR-0065 stands).** `Option<T>` is currently
necessary for `Option<T?>` and `Option<fn(A) -> B>`, because `T??` is already the `??`
token and `fn(A) -> B?` means a function returning an optional `B`. Making the suffix
universal requires type grouping first, which is a larger change than the problem. The
fixture named `legacy_option_forms-01.wzi` is renamed: those are legal explicit forms, and
calling them legacy is the same error this record closes everywhere else.

## Rationale

The alternative was to leave the three clauses until the first release, on the theory that
removing them is churn. That inverts what they are for. Compatibility machinery is a cost
paid to protect existing programs, and with no existing programs it is a cost paid to
protect nothing while actively misleading: a reader who meets `opaque-keyword` learns that
Wizzy had another spelling recently, which is true of the implementation and false of the
language.

The import case decides it. A rejected program that still gets a working binding is not a
kindness; it is two languages disagreeing inside one compiler, and the disagreement
surfaces later as a rename that moves a name the checker never really had. Recovery and
compatibility look alike from the outside and are opposites: recovery keeps a broken file
analyzable, compatibility keeps an old file meaningful. Only the first is owed here.

Separating the surface forks from the cleanup is the other half. Both were reachable from
this work, and both would have been decided by deletion order rather than by evidence if
the cleanup had been allowed to reach them. Recording them as decided, with the
measurement and the revisit condition attached, keeps
[CONTRIBUTING](../../CONTRIBUTING.md)'s "no open questions in the docs" rule honest without
pretending the questions are closed forever.

## Revisit if

- **Import aliases**: checked-in Wizzy outside `examples/` shows the same one-sided
  redundancy the examples do, meaning most imports in real multi-module programs repeat
  their last segment. The rehearsal is the current counter-evidence at 20 renames out of
  23. A superseding ADR must also say what an optional alias does to collisions, to
  ADR-0093's type imports, and to semantic rename.
- **Optional type syntax**: type grouping lands for another reason, so `(T?)?` and
  `(fn(A) -> B)?` become writable and the suffix could be universal without a compiler
  exception for the `Option` name.
- **`[:]`**: authors or generators are observed writing it, which would make it a real near
  miss deserving a permanent teaching diagnostic of the kind `no-string-slice` is.
- **Any of the closed migrations**: a distributed Wizzy artifact is found that accepted the
  retired spelling. That artifact is a compatibility baseline, and ADR-0104 already says
  what follows.

**Amended 2026-11-21 by [ADR-0217](0217-a-package-names-its-language-level-and-a-minimum-toolchain.md).** The
rule that diagnostics drop "old", "now", "migration" and "was removed" keeps governing recovery diagnostics.
A targeted error under [ADR-0126](0126-stability-is-earned-in-stages.md)'s law 2 is the exception: it names
the language level and the change at that level, because the level is a current fact of the package.

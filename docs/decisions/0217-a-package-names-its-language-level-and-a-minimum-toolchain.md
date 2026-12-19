# ADR-0217: A package names its language level and a minimum toolchain

- Status: accepted
- Date: 2026-11-21
- Extends: [ADR-0126](0126-stability-is-earned-in-stages.md) (laws 2 to 6 become the machinery G-116
  names: a manifest level, a toolchain pin, an old-level mode, `wzi fix --to`, a cross-level package
  policy and a compatibility corpus)
- Supersedes in part: [ADR-0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md)
  (the undecided `language-level` key is `level` and `toolchain` in `[package]`)
- Amends: [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md) (a targeted error under law 2
  names the level and the change)

## Problem

[ADR-0126](0126-stability-is-earned-in-stages.md)'s law 4 says a project names a language level in its
manifest and pins a verifiable toolchain, and law 5 says the compiler supports the current and the previous
level. Nothing reads either. [ADR-0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md)
left `language-level` undecided for G-116, the closed `[package]` table refuses any key but `name` and
`version`, and the lock's toolchain row is recorded and never compared. Without the machinery the first
breaking change after the Foundation Baseline has nowhere to land: no level to read old source at, no
migration that is one transaction, and no rule for a graph whose packages are at different levels.

## Program

[compiler/](../../compiler/), the production compiler's front end and formatter, is the program ADR-0126 says pins a level and
is migrated by every transition. [crates/wizc/tests/programs/levels/](../../crates/wizc/tests/programs/levels/)
holds the manifest fixtures, the programs pinned to each level, and the migration and cross-level projects.

## Decision

**A package's `[package]` table may name a `level` and a minimum `toolchain`; every module is read at its
package's level by switches in the lexer, the parser and the checker; `wzi fix --to <level>` moves the root
package one level up as one transaction; packages at different supported levels depend on each other in
either direction.**

- **The keys.** `level` names a supported level. Absent, it is the first level, permanently, as an edition
  absent from a Rust manifest is 2015. `toolchain` is the oldest release that builds the package, written
  `major.minor.patch` with no prerelease, and absent it names none. `wzi new` writes both, at the current
  level and the running release. Source with no package file is read at the toolchain's current level.
- **The refusals.** Before anything compiles, a root or dependency package file whose level this toolchain
  does not read is `unsupported-level`, naming the package, its level, the running toolchain and the levels
  it reads, and one that needs a newer toolchain is `toolchain-too-old`, naming both releases. A newer
  toolchain that reads the level builds, as Go's minimum does. Nothing switches or downloads a toolchain.
  The lock's toolchain row stays a record of the writer that makes nothing stale.
- **The identifier.** The first level is `2026`, a year, named apart from the toolchain's numbering. A level
  is a rare, named event: a later one is named by the year it is declared. If two levels are ever declared
  in one year, the record that declares the second decides its name then; no suffix scheme exists before
  that. The compiler holds the identifier in one place.
- **Old-level mode.** A level is a set of switches between adjacent levels, and at most two levels are
  supported. The level is part of a source input's key, so one text at two levels is two inputs; the
  lexed tokens carry it to the parser and the lowered module to the checker, and nothing below lowering,
  neither Core nor WIR-M, a backend, the runtime, bytecode, nor the native ABI, sees a level. The prelude,
  the standard modules and derived codecs are compiler-written and read at the current level. A switch, its
  targeted error and its fixtures are deleted together when its level leaves the window, which is law 2's
  lifetime. A form whose meaning changes is a targeted error at one level and takes its new meaning at the
  next at the earliest, so source with no manifest never silently changes meaning.
- **Migration.** `wzi fix --to <level>` names the supported level just above the root package's own. It
  refuses unless the project checks without error at its level; computes each root module's edits on its
  tokens at that level, refusing where a rule has no edit to make, such as a rename onto a name the module
  already has; applies and formats them; checks every module again at the new level and refuses on any
  error, listing every site, because a targeted error carries no automatic fix and a person resolves each
  one at the old level before moving again; settles the ordinary fixes and formatting at the new level; and
  commits the moved modules and the rewritten manifest through `wzi fix`'s commit, all or nothing. It never
  writes a dependency ([ADR-0205](0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md)); a
  dependency moves when its owner publishes a moved version.
- **No `wzi migrate`.** No transition has steps that depend on each other. Law 6's trigger is an
  `overlapping-fixes` refusal between two rules of one transition, or a rule that needs another rule's
  output; either brings the command back.
- **Cross-level packages.** Each module is read at its own package's level and only checked interfaces
  cross: names, types, effects and conformances, never source text. A package name avoids a keyword at
  every supported level; an exported name the importer's level reserves cannot be written there, and with no
  raw identifiers its exporter renames it. Go's rule that the root's level bounds its
  dependencies' is not taken: Go needs it to prune the module graph, and this resolver does not read levels.
- **Targeted errors name their level.** A diagnostic under law 2 names the level and the change, and the
  note of [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md) that drops "now" and
  "migration" keeps governing every other diagnostic.
- **The rehearsal level.** The non-default Cargo feature `rehearsal-level` of `wizc`, forwarded by `wzi`,
  adds a test-only level `rehearsal` above the current one: a mutable binding is written `cell`, so `cell`
  is a keyword, `var` is reserved and draws `var-at-level` with a machine-applicable `cell`, and migration
  rewrites `var` to `cell` and the name `cell` to `cell_value` (law 1, a fix touching most files); and
  `byte_count()` draws `byte-count-at-level` naming `len()` and `encode_utf8().len()` (law 2, no automatic
  fix). It never ships in a default build, is not a supported level, and is removed in the change that lands
  the first real level transition, whose own two levels then carry the exercise.

## Rejected

- **The pin in `wzi.lock`.** A project with no dependencies has no lock, so the compiler's own source could
  not pin a level, which ADR-0126 requires.
- **A retained frontend per level.** Two lexers and parsers must agree on one tree, and every recovery fix
  lands twice; a switch is one branch at the point a level differs.
- **A `YYYY-MM` identifier, or one numbered with the toolchain.** The month adds nothing a rare, named event
  needs, and a toolchain number reads as a release.
- **The root's level bounding its dependencies'.** It buys graph pruning this resolver does not do, and it
  would forbid an old package from depending on a newer library.
- **`var` to `mut` for the rehearsal.** `mut` already appears in two refusal fixtures; `cell` also exercises
  a reservation that collides with existing names, the harder case.

## Interactions

- **Memory, effects, authority, concurrency:** none. A level changes only what precedes lowering.
- **Tooling:** `wzi fix --to`, `wzi new` writing both keys, `wzi fmt` reading each file at its package's
  level, and `wzi capabilities --json` reporting the running toolchain, the root's level and pin and each
  member's level.
- **Native and component boundaries:** bytecode, the native ABI, the lockfile and the query protocol keep
  their own versions and never take a level.
- **Self-hosting:** the compiler's source pins a level, and at M4 the same migration runs over it as a
  project root.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). Every existing package reads
the first level and no program changes meaning. G-116 holds only after the Foundation Baseline (G-111) is
declared; this record builds the machinery before it and claims nothing held.

## Acceptance

`cargo test -p wizc --test corpus` and `cargo test -p wzi`, each also with `--features rehearsal-level`.
The rehearsal over every Wizzy source of the repository is evidence retained outside the tree
([ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)).

## Rationale

The level is a fact of the source, so it belongs where the source is named and in the key the source is
cached by; once there, every phase that reads tokens reads it for free and nothing after lowering can see
it. One migration command that reuses `wzi fix`'s commit keeps one transaction mechanism.

## Revisit if

A level change needs Core or a backend to see a level, two rules of one transition overlap, or a
dependency at an older level exports a name the newer level reserves often enough to need an escape
spelling.

**Amended 2026-12-19 by [ADR-0239](0239-seven-corrections-close-the-gate-1-audit.md).** The rehearsal the Acceptance names runs over every package of the repository that checks at the current level. A source with no package file has no level to migrate, and the targeted error covers it.

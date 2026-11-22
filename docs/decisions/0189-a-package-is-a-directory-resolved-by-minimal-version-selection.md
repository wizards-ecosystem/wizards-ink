# ADR-0189: A package is a directory resolved by minimal version selection

- Status: accepted
- Date: 2026-11-09
- Extends: [ADR-0009](0009-layered-authority.md), [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md),
  [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md)
- Amended by: the owner's 2026-11-10 decisions (see the amendment note below),
  [ADR-0203](0203-eight-corrections-close-the-m2-audit.md)
- Superseded in part by: [ADR-0217](0217-a-package-names-its-language-level-and-a-minimum-toolchain.md)
  (the `language-level` key is decided: `level` and `toolchain` in `[package]`)

## Problem

G-073 is the row where `wzi.toml` returns, and nothing yet says what it contains, how a graph of
packages becomes one build, or what a lock pins. Four contradictions in the law decide the shape.

- **C8, one word for two things.** [ADR-0009](0009-layered-authority.md) says manifests "are *derived* by
  `wzi capabilities` from the effect system ... never hand-written", while
  [ROADMAP.md](../../ROADMAP.md) line 356 (G-073) says "`wzi.toml` returns in this row and only here" and
  [spec/09-modules.md](../spec/09-modules.md) line 26 says "A project has no manifest at this stage". One
  word names a derived report and a hand-written file.
- **C7, where the policy lives.** [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)
  line 129 says only "a policy file in the project", and the decision point at
  [ROADMAP.md](../../ROADMAP.md) line 589 ("Lockfile, policy-file and registry-protocol names") lists the
  candidates "`wzi.lock`; a `[policy]` table in `wzi.toml`" and no registry protocol at all.
- **C6, the default.** ADR-0129 line 132 makes `warn` "the default for runtime authority expansion",
  [design/authority.md](../design/authority.md) lines 253 to 255 say "CI fails on unacknowledged deltas",
  and [launch/readiness.md](../launch/readiness.md) lines 236 to 237 say "denial is the default when
  requested authority exceeds it". The install diff record settles which is law; this record only has to
  give the policy a home.
- **C22, a missing edge.** [ROADMAP.md](../../ROADMAP.md) line 357 gives G-074 the dependencies "G-053,
  G-072", yet ADR-0129 lines 122 to 139 require transitive attribution and acknowledgments "recorded in
  the lockfile", which exist only after G-073.

Two older obligations land here as well. [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md)
decided that coherence "follows from ownership" and called it "the package-graph coherence stated here",
but the compiler has no package graph, so ownership is checked per project today. And the door in
[ADR-0176](0176-performance-numbers-are-information-not-doors.md) item 3, restated as item 7 of
[ADR-0180](0180-two-engines-with-separate-jobs.md), says packaging "waits on the ordinary corpus
differential and on the committed benchmark corpus running through general native lowering with matching
checksums". No M2 row names that door, so the first review of G-073 would stall on it.

## Program

A consumer and the package it depends on, in the shape this record admits. `wzi.toml` is the hand-written
package file. `wzi.lock` is written only by `wzi add`, `wzi update` and `wzi audit`.

```toml
[package]
name = "inventory"
version = "0.3.0"

[dependencies]
png_codec = { version = "1.4.0" }
sqlite    = { version = "2.0.1", registry = "main", targets = ["windows", "linux", "macos"] }
local_util = { path = "../local_util" }

[registries]
main = { path = "../registry" }

[policy]
declared = "warn"
inferred = "warn"
native = "warn"
provenance = "warn"
artifacts = "allow"
```

The module `import png_codec.decode` then names module `decode` of the dependency `png_codec`. Source
programs that import across packages do not exist yet; the accepted single-package corpus is
[examples/v0.3/config_loader.wzi](../../examples/v0.3/config_loader.wzi), which `wzi new` will wrap in
exactly this layout, and the multi-package witness is the vendored registry that
`crates/wizc/tests/fixtures/packages/` carries.

The packaging door of ADR-0176 item 3 and ADR-0180 item 7 is met. The retained corpus differential and the
benchmark checksums at `80cf76c` are the evidence ([docs/declarations/m1.md](../declarations/m1.md) holds
that revision and its record), and the door is about meaning and coverage with no timing in it. G-073 starts
with the door open.

## Decision

**A package is a directory with a `wzi.toml` and a `src/`, resolved by minimal version selection and pinned
by a `wzi.lock`.** Three nouns are fixed: the **package file** is the hand-written `wzi.toml`, the
**authority manifest** is the derived `wzi capabilities` report and is never hand-written, and the
**lockfile** is `wzi.lock`. The package file has a closed schema read by an in-tree strict subset-of-TOML
parser, and an unknown key or table anywhere is `error[unknown-package-field]`. `[package]` holds `name`
(the scaffold identifier rule, never `std`) and `version` (strict `major.minor.patch`, no prerelease). A
dependency key is the package name and the import namespace; `[dependencies]` entries are `{ version }`
(a minimum), `{ version, registry }`, `{ path }` (root package only) and `{ version, targets }` with the
closed vocabulary `windows`, `linux`, `macos`, where the lock holds the union and a host activates a subset
so the graph is host-independent. `[registries]` names directory registries. `[policy]` is root-only, one
file, with `declared`, `inferred`, `native`, `provenance` and `artifacts` each `allow`, `warn` or `deny`;
[ADR-0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md) owns what they mean.
`[build.<step>]` and `[plugin]` are owned by
[ADR-0191](0191-a-build-plugin-is-a-wizzy-program-with-a-declared-sandbox.md). A root-only table in a
dependency is rejected, never ignored. **The resolver selects, for each identity `(registry, name, major)`,
the maximum of the minimums reachable from the root, to the least fixpoint.** It is deterministic by
construction: versions are totally ordered within a major, the requirement function is monotone, the
fixpoint is unique, and every input is content-addressed, so one lock and one cache give one build list on
every host without registry access. There are no features; two majors of one package in one importer, a
cycle, a self-dependency, a dependency that shadows a module, a reserved name and a confusable name are
refused, and a yank never introduces a version while a locked yanked version still builds and `wzi audit`
reports it. `wzi.lock` has header `lock = "wizzy.lock-v1"` and holds the toolchain, the root, one
`[[package]]` row per member (version, source, tree digest, dependencies, authority and native facts,
plugins, provenance, yanked), `[[acknowledgment]]` rows and `[[trust]]` rows. Every consuming command
re-resolves offline from the locked artifacts and refuses on mismatch with `error[lockfile-stale]`,
`artifact-mismatch` or `missing-trust`; `--locked` is the only mode. The registry protocol is
**`wizzy.registry-v1`**: a directory with `registry.toml`, `index/<name>/versions.toml`,
`index/<name>/owners.toml` and `artifacts/<tree-digest>/` holding the package directory itself. An artifact's
identity is a **tree digest**, SHA-256 over the sorted listing `path\0sha256(content)\n`, with symlinks
refused. The cache is `<project>/.wzi/cache/<tree-digest>/`, verified by re-hashing on first use, and
`--offline` makes a miss `error[not-cached]`. The loader and checker take the **package graph as the unit of
coherence**: a module records its package, a dependency loads `src/` only, imports resolve `std.` to the
standard library, a bare name to this package's module and otherwise to a `[dependencies]` key, and
[ADR-0133](0133-an-interface-is-conformed-to-explicitly.md)'s ownership rule is checked over the whole build
list, with the spec/09 program limits counting the graph. Git sources and the `language-level` key are
explicitly **not decided**: a git source needs an external `git` child ([ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)
and the threat model's C12), though a registry directory may itself be a git checkout, and `language-level`
belongs to G-116 under [ADR-0126](0126-stability-is-earned-in-stages.md), which a closed schema can add
compatibly. This record closes the ROADMAP decision point "Lockfile, policy-file and registry-protocol
names".

## Rejected

- **A constraint solver (PubGrub or SAT).** It buys the newest compatible set, and nothing else in the
  toolchain needs a solver. Its answer shifts when a registry publishes a new release, so the lock would
  have to carry the whole result and a build could differ across hosts when a registry is unreachable.
  Minimal version selection needs no solver and is trivially fuzzable.
- **The `toml` crate.** It brings four crates and cannot be metered or cancelled under
  [ADR-0177](0177-three-kinds-of-compiler-limit.md)'s limits. The in-tree parser accepts the subset the
  schema uses and has its own fuzz target.
- **A git source or a network registry in M2.** A git source runs an external child with the user's
  authority, and a network protocol makes CI depend on a host the repository does not control. A directory
  registry is hermetic, and transport is rehearsed at Gate 3.
- **Features.** [ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md)'s per-gap rule applies to
  packages too: no program asks for conditional dependency edges, and each would multiply the lock.
- **One file for package and lock.** A hand-written file that a command also rewrites cannot keep comments or
  order, and the lock's fixed emitter would become a formatter for the package file.

## Interactions

- Memory: none.
- Effects: package facts feed `declared` and `inferred` rows in the lock from the same capture summaries
  [ADR-0080](0080-uses-projects-nominal-captures.md) defines. `ambient` across the boundary is
  [ADR-0194](0194-ambient-is-checked-where-a-package-boundary-is.md)'s.
- Authority: the authority manifest stays derived ([ADR-0009](0009-layered-authority.md)); the lock records
  its package category per member. The install diff, policy semantics and trust rows are
  [ADR-0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md)'s, and integrity
  is [ADR-0192](0192-package-integrity-is-identity-signature-and-drill.md)'s.
- Concurrency: none. Resolution and digesting are sequential and charged to the request budget.
- Tooling: `wzi new` writes `wzi.toml` and its scaffold tests flip; `wzi add`, `wzi update`, `wzi publish`,
  `wzi yank` and `wzi audit` are new; `wzi capabilities --json` gains a `dependencies` section. The run
  identity `sha256({toolchain, root tree, lock digest, active targets, trust output digests})` is printed by
  `wzi audit --json`, and every run, test and build refuses before launch when any input disagrees with the
  lock, which is what lets a pinned package run with only the `wzi` binary on the path.
- Native and component boundaries: the lock's `native` rows carry the evidence class of
  [ADR-0128](0128-there-are-two-foreign-boundaries.md); this record adds no boundary.
- Self-hosting: the self-hosted compiler is a package under this rule
  ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)). The in-tree parser and SHA-256 are
  Rust, beside `std.crypto`'s ordinary Wizzy one ([ADR-0139](0139-secrets-are-minted-under-their-own-effect.md));
  both are held to the same FIPS vectors, and neither replaces the other.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md), so under
[ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) nothing migrates. A project with no
`wzi.toml` keeps working as the single-package case it is today; `wzi new` starts writing the file. At the
Foundation Baseline the package-file schema, the policy vocabulary and the plugin declaration join the
language level ([ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)), and the
lockfile schema is versioned by its header.

## Acceptance

`crates/wizc/tests/packages.rs` covers the parser and schema (every key with its validator and consumer, and
`unknown-package-field`), the lock emitter, and each refusal named above with a success and an abnormal-exit
case; `crates/wzi/tests/packages.rs` runs the commands; [`crates/wzi/src/scaffold/tests.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wzi/src/scaffold/tests.rs) pins the new
scaffold. Two fuzz targets, `package_resolver` (permutation invariance, satisfaction, minimality, lock
freshness, no panic, budget charged) and `package_file_parser` (parse, emit, parse is a fixpoint; bounded
allocation), join `fuzz/` and `scripts/fuzz_matrix.py`. A CI job runs the fixture package with only the
`wzi` binary on the path, then offline, and compares the run identity across hosts. The same-graph-on-every-host
claim is argued by the determinism argument above (`argued`) and tested by that job (`tested`).

## Rationale

Go's modules showed that a minimum-only requirement with a max-of-minimums rule gives reproducible builds
without a solver or a lock-time search ([Cox, Minimal Version Selection](https://research.swtch.com/vgo-mvs)),
and the lockfile design-space survey finds the same trade between solver freedom and lock size
([arXiv 2505.04834](https://arxiv.org/abs/2505.04834)), with Go's separation of identity from resolution as
the lean end (`cited`). Wizzy wants the lean end because its lock carries authority facts, and a lock that is
also the solver's output would make those facts churn on every publication. Splitting the three nouns
removes the one place a reader had to guess, and putting `[policy]` in the package file gives CI and a
person the same file, so neither needs a second source for what `deny` means. Content-addressed directory
artifacts need no archive format, no archive crate and no unpacker, which is the smallest thing a registry
can serve and the easiest to hash identically on every host.

## Revisit if

A real package set needs a version the minimum rule cannot express without a root-level bump on every
update, or a second registry transport arrives that cannot serve a directory. Either would be evidence to
supersede the resolver or the protocol; a git source or `language-level` is a new record, not a revisit.

**Amended 2026-11-10.** The lock is the source of truth for the build list, and resolution runs only
in `wzi add` and `wzi update` (owner decision 2026-11-10). A consuming command does not replay the
resolution offline: it checks, from locked artifacts alone, that the lock satisfies every need of the
root and of every locked member and that every member is reachable, because a superseded version's
requirement can raise a pin and superseded versions are not locked. Two majors of one package coexist
under `name@major` module labels.

**Superseded in part 2026-11-21 by [ADR-0217](0217-a-package-names-its-language-level-and-a-minimum-toolchain.md).**
"`language-level` belongs to G-116" is decided there: `[package]` takes `level` and `toolchain`, the closed
schema adding both compatibly, and the Revisit-if's "`language-level` is a new record" is that record.

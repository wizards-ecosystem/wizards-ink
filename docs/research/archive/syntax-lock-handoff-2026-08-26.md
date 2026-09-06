# Syntax-Lock Handoff — 2026-08-26

> **Archived 2026-09-06.** A historical handoff, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

This is the durable resume point for the consolidation pushed after the interrupted
foundation pass. It records what is implemented, what is only decided, and the exact order
of the known remaining pre-lock work. It is not an inventory of post-lock v0.3 research or
final-engine optimization. The governing ADRs and spec remain authoritative.

> **Historical checkpoint.** The implementation queues below describe this handoff, not
> current repository status. The live [foundation matrix](../foundation-law-matrix.md) now
> records opaque types, structural linearity/unwind, nominal summaries, the runtime
> driver/deterministic scope, process operations, generated inventory, and executable
> Core gate as held.

## What this checkpoint completes

- Deep constant planning, exhaustiveness, derived-trait solving, resource-shape solving,
  value comparison, key conversion, and acyclic destruction no longer depend on the Rust
  call stack at guest depth.
- List slices are O(1) shared windows with copy-on-write mutation; acyclic recursive values
  drain iteratively in safe Rust.
- Finite Float equality and order agree, including signed-zero ties (ADR-0069).
- Callable-field/UFCS viability is transactional and input-local (ADR-0070), including
  labels, defaults, bounds, inout exclusivity, typed holes, and recovery.
- The tree walker is an explicit continuation machine, and REPL item/closure identity is
  stable across appended input.
- Identity-owned task results and channel messages require structural `Data` (ADR-0071).
- Function and closure parameters accept irrefutable patterns. Argument roots are reserved
  before nested bindings, both backends run the same destructuring prologue, plain names
  retain optional external labels, and resource ownership follows nested bindings
  (ADR-0072).
- Valid jump expressions can no longer lower to recovery-only `Missing` nodes. The two
  catalogue shapes that exposed this—an empty match arm and `?? break`—run on both
  backends without adding a runtime fallback.
- Imports require `import path as binding`. Loading follows `path`, resolution exposes only
  `binding`, duplicate/colliding aliases are deterministic errors, the formatter preserves
  comments and CRLF, and the old spelling has one machine-applicable insertion
  (ADR-0052).
- All six fixed-width `Int` bit functions are available directly and through UFCS, with
  exact cross-backend invalid-shift panics (ADR-0073).
- The discovered ADR-0068 problem catalogue contains 12 solutions covering all 14 required
  categories. Every solution checks, formats, and passes its tests on the VM and tree
  walker. Its surviving language evidence is deliberately narrow: heap repair machinery
  is verbose, and printable-ASCII palindrome traversal/classification is awkward but still
  meets its bound.
- Markdown spec fences are parsed as real CommonMark fences, every runnable snippet is a
  canonical fixture, and only ten genuine prose/future-syntax opt-outs remain.
- ADRs 0074–0077 close top-level value casing, exact naming grammar/rename semantics,
  nullary-variant value semantics, and `sort_by_key` evaluation/failure behavior.
- ADR-0079's single explicit `callee<T...>(...)` form replaces the four collection-only
  parser nodes. Direct and qualified generic functions, structs, payload variants, and
  generic builtins share one checker path; stored structural values stay positional and
  exact-arity; formatter and both backends are gated.
- ADR-0075's exact name classes are enforced on declarations, binders, imports, effects,
  and real module filenames. Pattern case is grammatical before type recovery; struct
  construction shorthand is implemented with its two semantic identities. The shared
  definition/occurrence graph drives `Session::rename`, the query service, revision-aware
  LSP `documentChanges`, and the same all-or-none canonical migration used by `wzi fix`.
  Versioned examples and golden filenames are canonical.
- ADR-0076's bare variants resolve only from the current module and prelude; imported
  variants use `binding.Enum.Variant` in expressions and patterns. Two enum candidates
  are always `ambiguous-variant`, nullary variants are values and never calls or implicit
  functions, payload variants remain constructor values, and struct collisions obey the
  written label/rest/value/call shape plus only genuinely constraining expected types.
  Rename and both backends consume the same resolutions.
- ADR-0077's `Desc<T>` uses the ordinary enum representation and reverses only shared
  derived order. `sort_by_key` is ordinary Wizzy prelude code: keys run exactly once
  front-to-back before writeback, callbacks propagate effects and may suspend, ties are
  stable, and a failed call leaves the caller's list unchanged.

## Law reconciliation closed on 2026-08-27

These were pre-lock blockers, not implementation details a backend could choose. Their
law is settled; remaining implementation is recorded in the matrix/backend queue:

1. **Reserved syntax and suspension contracts — ADR-0078.** Contracts use future
   `requires`/`ensures`; non-suspension is inferred; `where` and `@` stay shut.
2. **Constructor call interfaces and explicit type application — ADR-0079.** Direct
   resolved calls keep labels/defaults/shorthand; stored function values are positional;
   general all-or-none `callee<T...>(...)` is the one explicit application.
3. **Deterministic-scope surface — ADR-0083.** The sole spelling is
   `scope deterministic {}`; its capture/channel/external-owner discipline and unified
   production/simulation/replay driver subsequently landed.
4. **Foundation law matrix — complete.** The indexed
   [matrix](../foundation-law-matrix.md) maps governing law through evidence. ADRs 0080–0085
   reconcile capture, capability, resource/unwind, runtime/determinism, information flow,
   and the formal gate.

## Decided but not implemented at this checkpoint

These are not hidden behind a passing checkpoint:

1. **Bootstrap/process subset (ADRs 0062, 0082, and 0083).** Do not add three direct host calls to the
   current `Host`. First introduce one real/simulated runtime-driver seam for stdout,
   stderr, stdin, args/env, filesystem, time/sleep, and randomness. Then implement sorted
   immediate-basename `fs.list_dir`, non-newline `io.eprint`, structured process exit, and
   `main -> Result<(), E: Show>`. `exit` must be a machine termination distinct from panic,
   including inside a spawned task. ADR-0083 fixes portable codes at `0..255`, and
   ADR-0082 supplies the shared re-entrant unwind protocol. Also distinguish `proc.spawn` (full
   authority) from bare `proc` (exit) in authority analysis. Begin only after the
   capability/resource/liveness matrix fixes the governing law.
2. **Generated prelude inventory.** Replace the incomplete hand-maintained inventory with
   one exact generated/snapshotted list shared by docs and tests after the remaining
   surface lands.
3. **Syntax-lock exit audit.** Run a fresh independent model against only the current spec
   and tasks, retain its generated programs/results, triage only reproducible bucket-three
   language evidence, reconcile ROADMAP/CONSIDERATIONS/spec, then run the full debug and
   release gates. Only then transition from implementation into syntax lock.

## Resume order

The dependency order is deliberate:

1. **Done:** build the governing-law/status matrix and settle the reserved-ledger,
   constructor-call/type-application, and deterministic-scope surface conflicts;
2. **Done:** implement general explicit type application and the direct/value call boundary;
3. **Done:** semantic occurrences/workspace edits, naming migration, and struct shorthand;
4. **Done:** bare variants and nullary value semantics;
5. **Done:** `Desc`/`sort_by_key`;
6. **Done:** implement opaque types, `Copy`, structural cleanup, and full capture summaries;
7. **Done:** complete the executable Core relation, then build the runtime driver/process
   subset and deterministic-scope checker/runtime;
8. **Done:** generate the prelude inventory and run the final repository gates.

Import aliases landed because semantic module bindings are a prerequisite for a correct
cross-file rename. `Desc` followed variants so its explicitly registered prelude
constructor and bare-variant index count the definition once.

## Verification at handoff

Focused debug and release gates passed for parameter patterns, resource signatures,
callable viability, evaluator jumps, spec fences, the problem catalogue, and bitwise
semantics. The import-alias tranche passed all library tests plus its import, fixture,
fix-it, project, and spec-fence suites. The repository-wide handoff gates also passed:
`cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test --all-targets`, `cargo test --release --all-targets`, strict warning-free
`cargo doc --workspace --no-deps`, `cargo test --doc`, `cargo build --release`, release-CLI
checks and formatting over both versioned example corpora, the ignored 20,000-program
differential soak, and `git diff --check`. A final parser audit also found and fixed an EOF
hang in malformed `for`-header lookahead, with unmatched-parenthesis and bracket
regressions.
The bare-import ratchet finds exactly one intentional source: the diagnostic fixture that
proves a missing alias is rejected.

The ADR-0075 tranche passes the compiler and frontend all-target suites and warning-free
Clippy. Its focused evidence covers the exact grammar, expected-enum lowercase typo,
shorthand dual identities, overload/field/effect/module rename, canonical migration,
collision refusal, complete-project refusal, LSP client versions and file operations,
CLI dry runs, staged commit rollback, and stale-source protection.

The ADR-0076 tranche passes focused checker, project, rename, explanation, formatter, and
tree-walker/VM gates. Its fixtures cover nullary call rejection in bare and qualified
forms, no eta expansion, unconditional two-enum ambiguity, all struct collision shapes,
imported three-segment patterns, import-binding rename, and lowercase imported-variant
teaching help.

The ADR-0077 tranche passes trait/resource boundaries, effect trace and stable-tie
fixtures, panicking REPL rollback, suspension on the ordinary Wizzy stack, 50,000-deep
comparison, tool visibility, canonical formatting, and tree-walker/VM differential gates.

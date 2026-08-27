# Syntax-Lock Handoff — 2026-08-26

This is the durable resume point for the consolidation pushed after the interrupted
foundation pass. It records what is implemented, what is only decided, and the exact order
of the known remaining pre-lock work. It is not an inventory of post-lock v0.3 research or
final-engine optimization. The governing ADRs and spec remain authoritative.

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
  nullary-variant value semantics, and `sort_by_key` evaluation/failure behavior before
  implementation begins.

## Law reconciliation still required

These are pre-lock blockers, not implementation details that a backend may choose:

1. **Reserved syntax and suspension contracts.** ADR-0036 accepts refinement `where`,
   while ADR-0056 permanently shuts `where`; ADR-0018 proposes `@nosuspend`, while
   ADR-0047/0056 reject annotations and permanently shut `@`. Supersede the losing records
   explicitly, then align the lexical ledger, diagnostics, roadmap, design, and spec.
2. **Constructor call interfaces and explicit type application.** ADR-0017/0050 call
   constructors ordinary first-class functions while constructor labels and shorthand are
   not represented by function types. Settle whether a stored constructor retains call
   labels or is no longer an ordinary function. In the same checkpoint, resolve the four
   privileged collection type applications versus a general `f<T>(...)` mechanism. Bare
   variants and shorthand must not be implemented on an undefined call interface.
3. **Deterministic-scope surface.** ADR-0031 accepts schedule-independent deterministic
   scopes but gives no concrete grammar. Decide the spelling before syntax lock, then
   implement its checker/runtime discipline and ADR-0030's two-driver scheduler seam or
   move that implementation to an explicit post-lock roadmap checkpoint.
4. **Foundation law matrix (CONSIDERATIONS Stage E).** Generate one indexed matrix from
   governing ADR through supersession, normative spec, backend status, fixtures, and
   evidence class. Use it to reconcile the remaining effect/capture model, capability
   abstraction, resource composition and re-entrant cleanup, channel guarantees, and
   liveness/formal claims. The bootstrap driver and process-exit law depend on this pass;
   newest-looking prose is not a decision.

## Decided but not implemented

These are not hidden behind a passing checkpoint:

1. **Semantic naming and project rename (ADR-0075).** Build a stable definition/occurrence
   graph, including argument labels and dual-identity struct shorthand. `Session::rename`
   must return an atomic multi-file workspace edit with file renames, collision checks,
   revision checks, virtual formatting, and a full recheck. Then enforce the exact
   `snake_case`/`UpperCamelCase` grammar and migrate declarations and real module filenames.
   Do this before bare variants so uppercase typo recovery cannot become name resolution.
2. **Bare variants and construction shorthand (ADRs 0050 and 0076).** Unit variants are
   values, payload variants remain first-class constructors, imported variants stay
   qualified, two same-named enum variants are always ambiguous, and struct/variant
   collisions use the recorded call shape. Shorthand occurrences must preserve separate
   field and local identities for rename. Begin only after the constructor-call-interface
   law above is settled.
3. **`Desc<T>` and `sort_by_key` (ADRs 0048 and 0077).** Register `Desc` as an ordinary
   one-payload nominal enum and special-case only its reversed derived order. Keep
   `Ty::Enum`/`Value::Enum`; do not create parallel representation variants. Implement
   `sort_by_key` in `prelude.wzi` as stable decorate-sort-undecorate: keys exactly once,
   front-to-back, all before assignment, effects and suspension allowed, list order
   unchanged if key evaluation fails. Required regressions include nested `Desc`, whole
   tuple reversal, signed-zero ties, unorderable elements with ordered keys, resource and
   hash boundaries, effect trace, panic, suspension, and deep comparison.
4. **Bootstrap/process subset (ADR-0062).** Do not add three direct host calls to the
   current `Host`. First introduce one real/simulated runtime-driver seam for stdout,
   stderr, stdin, args/env, filesystem, time/sleep, and randomness. Then implement sorted
   immediate-basename `fs.list_dir`, non-newline `io.eprint`, structured process exit, and
   `main -> Result<(), E: Show>`. `exit` must be a machine termination distinct from panic,
   including inside a spawned task. Before implementation, amend ADR-0062 to settle exit
   code bounds and resource cleanup; full guest cleanup currently needs the same re-entrant
   unwind machinery still deferred for panic. Also distinguish `proc.spawn` (full
   authority) from bare `proc` (exit) in authority analysis. Begin only after the
   capability/resource/liveness matrix fixes the governing law.
5. **Generated prelude inventory.** Replace the incomplete hand-maintained inventory with
   one exact generated/snapshotted list shared by docs and tests after the remaining
   surface lands.
6. **Syntax-lock exit audit.** Run a fresh independent model against only the current spec
   and tasks, retain its generated programs/results, triage only reproducible bucket-three
   language evidence, reconcile ROADMAP/CONSIDERATIONS/spec, then run the full debug and
   release gates. Only then transition from implementation into syntax lock.

## Resume order

The dependency order is deliberate:

1. build the governing-law/status matrix and explicitly settle the reserved-ledger,
   constructor-call/type-application, and deterministic-scope surface conflicts;
2. semantic occurrences/workspace edits and naming migration;
3. bare variants and struct shorthand;
4. `Desc`/`sort_by_key`;
5. reconcile capability/resource/liveness law, then build the runtime driver and process
   subset;
6. implement or durably schedule deterministic scopes and the two-driver seam without
   leaving an unspecified surface;
7. generate the prelude inventory and run the independent syntax-lock audit.

Import aliases already landed because semantic module bindings are a prerequisite for a
correct cross-file rename. `Desc` follows variants only so its explicitly registered
prelude constructor and future bare-variant index cannot count the same definition twice.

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

# Wizzy: Working Standards

Wizzy (The Wizard's Ink) is a new programming language. These standards apply to every
contributor, human or AI. Design docs are law:

- `docs/decisions/`: every design decision (ADRs). Never contradict one; supersede it
  (process in `CONTRIBUTING.md`).
- `docs/spec/`: the v0.1 language spec. `docs/design/`: decided architecture.
- `examples/v0.1/` is the acceptance corpus: every program there must work. Examples are
  design tests: if new syntax reads badly in an example, the syntax is wrong, not the
  example.
- `docs/declarations/`: one page per milestone, naming the revision, rows, record and
  evidence tag; evidence lives outside the tree
  ([ADR-0174](docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)).
  Before deciding how to implement a phase or chunk, read the ADRs and spec that cover it;
  when the work lands, update the docs it changed before calling it done.

## North star

Every decision is judged against these ten, confirmed by the owner on 2026-12-07.

1. **Simple source, sophisticated compiler.** The programmer writes a small program; the
   compiler carries the hard reasoning: types, effects, ownership, authority, concurrency,
   cleanup.
2. **Frontier and research-backed.** Each design takes the strongest applicable result from
   the research and from prior art, named in its record. Novelty is claimed only where it is
   shown.
3. **One way per job.** A small surface; a feature earns its place by removing something or
   by doing what nothing else can.
4. **Safe by construction.** Value semantics with no lifetime syntax, structured concurrency,
   checked effects and capabilities: no data races, no ambient authority, cleanup at a place
   the text shows.
5. **No hacks, no shortcuts, no legacy.** Fix causes. Cut over to
   the best design now and delete what it replaces.
6. **Fast and honest.** Native executables, measured on a named machine, losses published
   beside wins. No claim goes past its evidence.
7. **Self-hosted as proof.** The compiler and tools are written in Wizzy, designed for Wizzy,
   never ported.
8. **Beautiful and predictable.** Code means what it says between two lines; a reader can
   predict copies, moves, suspension and cleanup; diagnostics teach.
9. **Human-first, agent-ready.** Complete without any AI; the compiler's answers make agents
   better as a consequence.
10. **Lean.** Few tests, each pinning a real contract; short current docs one reference can
    teach from; land on `main` continuously.

## Absolutes

- **No hacks, no shortcuts, no workarounds, ever.** Fix root causes. If something can't
  be done properly yet, it isn't done: fail clearly and say which phase delivers it. No
  special case keyed on a name or a test, no allow-list of known failures, no retry or
  sleep in place of a fix, no silenced lint.
- **Code comments are rare, sparse, and short.** Only for a needed distinction, an
  unclear function, or a decision directly affecting that code that intuition can't
  recover from the code itself. Never restate what the code says, what git history
  records, or what the docs explain. No long prose comments.
- **Simple and powerful: one mechanism per job.** If two constructs are secretly one,
  ship one.
- **No inert configuration.** A config field is introduced only in the change that
  validates and consumes it. An unknown field on a supported config surface is rejected,
  never silently ignored.
- **Locks cover state, not work.** Never hold a shared-state lock across compiler
  analysis, a callback, host I/O, cancellation, suspension, or other externally controlled
  work unless an invariant strictly requires it. Copy what the work needs, unlock, then do
  the work.
- **Failure boundaries are tested on the abnormal exit too.** Every new boundary that owns
  a failure gets a success test and an abnormal-exit test: ordinary failure plus
  cancellation, panic, or resource limit wherever that path exists.
- **Direct over abstract.** Prefer plain functions and explicit values. Introduce a
  dependency abstraction only once multiple real implementations or a genuine
  architectural boundary requires it.

## Rust

- Edition 2024. Checks run in tiers
  ([CONTRIBUTING.md](CONTRIBUTING.md#checks-run-in-tiers),
  [ADR-0148](docs/decisions/0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md)):
  `cargo check`, Clippy and the changed module's tests while writing;
  `python scripts/verify.py land` once per batch landing on `main`; `verify.py changed` for the
  deep checks what changed needs; `verify.py night` unattended. `verify.yml` runs all three on hosted runners.
- Small modules, flat hierarchies, no premature abstraction. Match existing style.
- Prefer corpus programs with expected output or diagnostics, differential VM-against-native
  runs and fuzzing over hand-written Rust tests. A new check names the published method it
  follows.
- Take the dependencies the work needs. A licence list or naming guard that only slows work
  is removed, not worked around. Keep non-Rust tooling small.
- The compiler library is `crates/wizc`; every frontend (`wzi` CLI, future LSP/MCP) is a
  thin client of its queries. Representation-aware code stays behind `Value`/`Heap`.

## Pace

- The job is shipping the roadmap. Write substantial code between expensive checks, never
  long stretches without the cheap ones: a lane's checks and the landing check are feedback,
  the deep checks and the night are evidence.
- Never run, wait on, or poll a nightly job (compiler-memory, fuzz, ASan, Miri, soak)
  inside a task. They run unattended; read their retained results.
- A lane runs only `cargo check`, Clippy and the named tests or corpus programs its change
  touches: never `cargo test --workspace`, a whole-corpus or ignored sweep, or `verify.py`.
  Never rerun a check at a tree where it passed.
- Size a task to a roadmap row or a delivery stage, not to a patch: one contract, many
  commits.
- From M3 on the integrator holds rows and milestones, many per record, from retained runs
  (ADR-0218). Do not prepare a record per row.

## Task boundaries

- A task keeps its original objective, base commit, allowed paths, and acceptance from
  start to finish. After a context reset or in a new session, reread them from the
  retained request before editing; do not reconstruct them from the diff.
- A failure met along the way is fixed where it occurred. It becomes repository-wide
  policy only with owner authorization and evidence, never by generalizing a patch.
- Governing records, tests, and the task contract are never edited to make a patch
  look compliant.
- Review the cumulative diff from the task base, not only the latest patch. The workflow
  is in [CONTRIBUTING.md](CONTRIBUTING.md#task-boundaries).
- When work lands, delete its branch, worktree and backup refs, local and remote, in the
  same step. GitHub keeps only `main`, with no bot pull requests.
- Commits use the owner's GitHub no-reply address: set it as `user.email` in any new clone
  before committing. History is never rewritten.

## Tests

- The suite is minimal. Keep a test only if it pins a contract a user could hit or a fixed real bug with non-trivial logic.
- A change adds at most one focused test, and only when it fixes a real bug. Prefer extending an existing test to adding a file.
- Never test prose, constants, tables, layouts, wiring or source text; what must hold of the source is a lint, a deny or a type.
- A flaky or slow check is deleted, not fixed.
- Builds and tests run on GitHub's hosted runners, on the laptop when it is available and, at the lowest priority, in
  the desktop's WSL; never in Windows itself.

## Docs

- Docs never fail a build: no test, script or CI step checks prose against code.
- Update the docs a change makes false in the same change; at a release, read the docs against the code and fix what drifted.
- Read [docs/writing.md](docs/writing.md) before changing a reader-facing page. Public copy describes
  Wizzy as a finished, state-of-the-art language: direct, capability first, with no disclaimers.

## Wizzy code (`.wzi`)

- Follows every ADR exactly: `let`/`var`, value semantics, `try` prefix, canonical
  `for`/`while`/`loop`, UFCS, `{}` interpolation, no string `+`, no `++`.
- The compiler in Wizzy is designed for Wizzy from prior art, not ported: matching the Rust
  compiler's output constrains behavior, not structure. Where natural Wizzy is slow or
  impossible, fix the language.

# Wizzy: Working Standards

Wizzy (The Wizard's Ink) is a new programming language. These standards apply to every
contributor, human or AI. Design docs are law:

- `docs/decisions/`: every design decision (ADRs). Never contradict one; supersede it
  (process in `CONTRIBUTING.md`).
- `docs/spec/`: the v0.1 language spec. `docs/design/`: decided architecture.
- `examples/v0.1/` is the acceptance corpus: every program there must work.
- `docs/research/`: prior investigation and handoffs. Before deciding how to implement a
  phase or chunk, read the ADRs, spec, and research that cover it; when the work lands,
  update the docs it changed before calling it done.

## Absolutes

- **No hacks, no shortcuts, no workarounds, ever.** Fix root causes. If something can't
  be done properly yet, it isn't done: fail clearly and say which phase delivers it.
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

- Edition 2024. Before any commit: `cargo fmt --all`, then
  `cargo clippy --all-targets -- -D warnings` and `cargo test` both clean.
- Unit tests colocated (`#[cfg(test)]`); corpus/integration tests in `tests/`.
- Small modules, flat hierarchies, no premature abstraction. Match existing style.
- The compiler library is `crates/wizc`; every frontend (`wzi` CLI, future LSP/MCP) is a
  thin client of its queries. Representation-aware code stays behind `Value`/`Heap`.

## Task boundaries

- A task keeps its original objective, base commit, allowed paths, and acceptance from
  start to finish. After a context reset or in a new session, reread them from the
  retained request before editing; do not reconstruct them from the diff.
- A failure met along the way is fixed where it occurred. It becomes repository-wide
  policy only with owner authorization and evidence, never by generalizing a patch.
- Governing records, tests, and the task contract are never edited to make a patch
  look compliant.
- Review the cumulative diff from the task base, not only the latest patch:
  `scripts/check_change_contract.py` reports every changed path against the declared
  scope. The workflow is in [CONTRIBUTING.md](CONTRIBUTING.md#task-boundaries).

## Documentation

- Read [docs/writing.md](docs/writing.md) before changing any reader-facing page.
- Write for the page's reader and purpose: answer first, terms defined where they first
  matter, one form per page (tutorial, how-to, reference, concept, project).
- Preserve semantics, evidence boundaries, and canonical ownership: normative words stay,
  a guarantee keeps its evidence class, a caveat stays beside its claim, and a fact is
  edited in the file that owns it.
- Update the affected documentation in the same change that makes it necessary.
- Verify examples against a real run and regenerate the views: the documentation tests,
  `pnpm --dir site check`, and `node scripts/generate_agent_reference.mjs --check`.
- Review the prose for clarity and specificity before calling the task done.

## Wizzy code (`.wzi`)

- Follows every ADR exactly: `let`/`var`, value semantics, `try` prefix, canonical
  `for`/`while`/`loop`, UFCS, `{}` interpolation, no string `+`, no `++`.
- Examples are design tests: if new syntax reads badly in an example, the syntax is
  wrong, not the example.

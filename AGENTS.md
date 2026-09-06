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

## Rust

- Edition 2024. Before any commit: `cargo fmt --all`, then
  `cargo clippy --all-targets -- -D warnings` and `cargo test` both clean.
- Unit tests colocated (`#[cfg(test)]`); corpus/integration tests in `tests/`.
- Small modules, flat hierarchies, no premature abstraction. Match existing style.
- The compiler library is `crates/wizc`; every frontend (`wzi` CLI, future LSP/MCP) is a
  thin client of its queries. Representation-aware code stays behind `Value`/`Heap`.

## Wizzy code (`.wzi`)

- Follows every ADR exactly: `let`/`var`, value semantics, `try` prefix, canonical
  `for`/`while`/`loop`, UFCS, `{}` interpolation, no string `+`, no `++`.
- Examples are design tests: if new syntax reads badly in an example, the syntax is
  wrong, not the example.

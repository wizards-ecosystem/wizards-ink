# Wizzy

**Wizzy** (*Wizards Ink*) is a statically typed programming language that gives the
compiler deep knowledge of effects, resources, authority, and concurrency — so humans
write simple code and machines write code safely. The best of Go, Rust, and Python,
readable by humans *and* AI.

Wizzy is in early development. Its executable v0.1 checkpoint is substantial, while later
accepted records and known law conflicts still require reconciliation before syntax lock;
see [Status](#status) and the
[current handoff](docs/research/syntax-lock-handoff-2026-08-26.md).

```wzi
import std.fs as fs

struct Point {
    x: Float
    y: Float
}

fn distance(a: Point, b: Point) -> Float {
    let dx = b.x - a.x
    let dy = b.y - a.y
    sqrt(dx * dx + dy * dy)
}

fn load_names(path: String) -> Result<List<String>, fs.Error> uses fs.read {
    let text = try fs.read_text(path)
    Ok(text.lines())
}

fn main() uses io, fs.read {
    match load_names("names.txt") {
        Ok(names) => {
            for name in names {
                print("Hello, {name}!")
            }
        }
        Err(e) => print("could not load names: {e}")
    }
}
```

## Key features

- **Immutable by default** — `let` / `var` bindings; mutation is always visible.
- **Value semantics everywhere** — no mutation-at-a-distance, made cheap by
  compiler-optimized reference counting with in-place reuse (the Lean 4 / Koka engine
  under a Swift-like surface).
- **Errors in types** — `Result` + a `try` prefix; no invisible exceptions.
- **Effects as honest signatures** — `uses fs.read` tells the whole truth about what a
  function can do, and the *tooling* maintains those clauses, not you.
- **Colorless concurrency** — any function may suspend; green threads, `spawn` +
  structured `scope`; no `async`/`await` coloring.
- **Layered authority** — capabilities are plain values; package permissions are
  computed from effects, not promised in a manifest.
- **AI-first tooling, AI never required** — the compiler is a queryable service (typed
  holes, partial-program tolerance, structured diagnostics), but no LLM is ever needed
  to parse, compile, or run Wizzy.

The full thesis, goals, and evaluation criteria live in [docs/vision.md](docs/vision.md).

## Status

Wizzy is **pre-0.1** — but Wizzy programs run, and everything below is tested.

**The original v0.1 implementation checkpoint is held.** A lossless mode-stack lexer, a
resilient event-based parser
(lossless syntax tree plus an arena AST), name resolution and type inference (generics,
closures with escape analysis, UFCS, labelled arguments and defaults, `inout` exclusivity,
match exhaustiveness with witnesses), a tree-walking interpreter with copy-on-write value
semantics, insertion-ordered maps, trapping `Int` arithmetic and Wizzy-level stack traces,
and `wzi fmt` — one canonical style, no options. Programs import project-local modules and
`std.fs` / `std.env` / `std.io` / `std.time` / `std.random`. The v0.1 spec
([docs/spec/](docs/spec/)) and acceptance corpus ([examples/v0.1/](examples/v0.1/)) run
clean, but later accepted syntax and migration work remains explicitly queued in the
syntax-lock handoff.

**v0.2 is most of the way there.**

- **Effects are enforced.** `uses` clauses are inferred across the call graph, checked in
  both directions, and written for you by `wzi fix`; a bare signature is a
  compiler-verified proof of purity; higher-order functions are effect-polymorphic with
  nothing to write; effects are declared (`effect ai`), never built in. `wzi effects`
  shows the tree, and `wzi merge` resolves the merge conflicts machine-written clauses
  would otherwise cause.
- **Traits are derived.** `Show`, `Eq`, `Ord` and `Hash` come structurally from the shape
  of a type, bounds (`<T: Ord>`) are the only trait syntax, map keys widen to any hashable
  type, and `xs.sort()` works on anything ordered.
- **The bytecode VM is the default backend** — register-based, type-specialised opcodes,
  guest frames as data — held to the tree-walker's exact behaviour by a differential gate,
  down to the text of every panic.
- **Structured concurrency runs.** Green threads with fuel-based preemption, `spawn` and
  `scope` where no task outlives the scope that started it, `Task<T>.join()`, and
  `Channel<T>` with rendezvous and buffered sends. Failure follows Trio: the first child
  panic cancels its siblings, and cancellation reaches even a thread that never blocks.
  Scheduling is deterministic, so a concurrent program prints the same lines in the same
  order every time.
- **Resources are linear.** `resource` makes uniqueness part of a type's public API:
  non-copyable, moves on use, use-after-move is a compile error with a note at the move,
  and a scope may not end with one still live. `return`, a failing `try`, `break` and
  `continue` close what they leave behind, newest first — and that implicit call's effects
  join the caller's clause.
- **The compiler is a service.** `wzi serve` answers queries over stdio, `wzi lsp` speaks
  the Language Server Protocol, and `wzi mcp` speaks the Model Context Protocol — three
  frontends over one dispatch table, so none can answer a question the others cannot. Ask
  for diagnostics with fix-its, the type at a position, what is in scope, where a name was
  written, or what a function here may do. `wzi explain <code>` is the long-form answer for
  a diagnostic, `wzi check --format sarif` feeds CI, `wzi doc` renders a program's `pub`
  `///` documentation (which the LSP also shows on hover), and `wzi repl` is a session
  that is just a program that keeps growing.
- **`???` is a typed hole**, which arrived early because the queries are what make it worth
  having. It checks as the type that belongs there, warns rather than errors, never
  cascades, and traps with that type if a running program reaches it. Ask `fits` and the
  compiler ranks what would fill it — dropping anything whose effects the enclosing `uses`
  clause would not allow. A cursor is a hole too: ask what belongs at a position and the
  answer comes back whether or not a `???` is written there.
- **Part of the prelude is Wizzy.** `map` and `filter` are ordinary generic functions in
  a prelude module compiled with every program, not builtins with a hole cut in the
  compiler for them. Their effects are inferred like anything else, and a callback they
  take runs on the Wizzy stack — so it may block, which a builtin's callback could not.
- **`inout` costs nothing.** `f(&x)` moves the value out of its place and the writeback
  puts it back, so what a callee mutates is held nowhere else and mutating it in place is
  not a copy. Writing through a place threads the same way, uniquifying one hop at a time
  rather than copying the structure. `xs.push(i)` and `xs[i] = v` are linear, where they
  used to be quadratic — the first piece of the memory engine, landed as
  [memory.md](docs/design/memory.md) specifies it. `wzi explain-memory` says what the
  engine decided and, at the end of every report, what it does not decide yet.
- **Authority is computed, not promised.** `wzi capabilities` derives what a program can do
  from its proved effects — what running it can do, what calling its public API can cause,
  and where each effect comes from — and `wzi run --allow io --allow fs.read` shrinks that
  before `main` starts.

**What is tested.** Every program in `examples/v0.1/` and `examples/v0.2/` lexes, parses
losslessly, checks clean, runs against golden output, passes its test blocks, is already in
canonical format, and carries an effect clause `wzi fix` would not rewrite. Formatting is
idempotent and never changes a program's syntax tree. The two backends are held to
byte-identical output, panic text and stack traces included — except where the
tree-walker refuses outright, which is structured concurrency, and says so. The CLI is
tested the way it is used: a scaffolded project, every command against it three ways
(inside it, by path, and on a single file), and the messages it gives when a file is
missing, has no `main`, or does not check.

**Next.** The rest of the memory engine — RC insertion and elision in WIR-M, drop-guided
reuse — and the benchmark comparison v0.2's exit gate measures.
See [ROADMAP.md](ROADMAP.md) for the path from v0.1 through self-hosting.

## Getting started

You need a recent stable [Rust toolchain](https://rustup.rs/).

```sh
git clone https://github.com/limbwizard/wizards-ink
cd wizards-ink
cargo build
cargo test

# What works today:
cargo run -p wzi -- run examples/v0.1/02-fizzbuzz.wzi
cargo run -p wzi -- test examples/v0.1/13-tests.wzi
cargo run -p wzi -- check examples/v0.1/07-errors.wzi --json
cargo run -p wzi -- new my-project
cargo run -p wzi -- fmt --check examples/v0.1
cargo run -p wzi -- effects examples/v0.1/11-read-file.wzi
cargo run -p wzi -- fix examples/v0.1/12-word-count.wzi
cargo run -p wzi -- explain missing-effect
cargo run -p wzi -- capabilities examples/v0.1/12-word-count.wzi
cargo run -p wzi -- run examples/v0.2/03-concurrency.wzi
cargo run -p wzi -- run examples/v0.2/04-resources.wzi
cargo run -p wzi -- doc --private examples/v0.2/01-traits.wzi -o traits.html
cargo run -p wzi -- explain-memory examples/v0.1/12-word-count.wzi
cargo run -p wzi -- repl
```

Inside a project scaffolded by `wzi new`, every command works without a file argument:
`wzi run` runs `src/main.wzi`, `wzi test` runs every test block under `src/` and `tests/`,
and `wzi check`, `wzi fmt`, `wzi fix`, `wzi effects`, `wzi doc`, `wzi capabilities` and
`wzi explain-memory` take the whole project. `wzi fmt` takes
no style options — one canonical style, decided once.

To use Wizzy from an editor, point it at `wzi lsp`; to give an agent the compiler, point it
at `wzi mcp`. Both speak their protocol over stdio and need no configuration.

## Documentation

| Where | What |
| --- | --- |
| [docs/vision.md](docs/vision.md) | Thesis, goals, evaluation criteria, research inspirations |
| [CONSIDERATIONS.md](CONSIDERATIONS.md) | Open items, conflicts and the work queue between the syntax records and the freeze — temporary |
| [docs/os-userland.md](docs/os-userland.md) | Considerations for Wizzy as an operating system's userland — decides nothing, names the forks |
| [docs/spec/](docs/spec/) | The language specification (13 chapters) |
| [docs/decisions/](docs/decisions/) | Accepted decision records and supersessions, with rationale; known unresolved conflicts are indexed by the syntax-lock handoff |
| [docs/design/](docs/design/) | Decided architecture beyond v0.1: memory, effects, authority, concurrency, tooling |
| [docs/formal/](docs/formal/) | Wizzy Core — the typed calculus the surface elaborates into, and what its theorems will be about |
| [docs/research/](docs/research/) | Evidence trail — adversarial reports on every pillar, the 2026-08-24 corpus review, the original-brief audit |
| [examples/v0.1/](examples/v0.1/) | Programs the v0.1 interpreter must run |
| [examples/v0.2/](examples/v0.2/) | Programs exercising v0.2: effects, traits, concurrency, resources |
| [examples/future/](examples/future/) | Design sketches of what is not built yet |
| [ROADMAP.md](ROADMAP.md) | v0.1 → v0.2 → v0.3 → self-hosting |

The compiler library is [crates/wizc](crates/wizc/); every frontend (the
[crates/wzi](crates/wzi/) CLI, future LSP/MCP) is a thin client of its queries.

## Contributing

Contributions are welcome — design feedback, spec defect reports, example programs that
stress the syntax, and Rust code alike. Start with [CONTRIBUTING.md](CONTRIBUTING.md)
for how decisions get made, and [AGENTS.md](AGENTS.md) for the working standards
(they apply to humans and AI agents equally).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual-licensed as above, without any additional terms or conditions.

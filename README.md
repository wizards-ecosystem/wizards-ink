# Wizzy

**Wizzy** (*Wizards Ink*) is a programming language for readable systems software. It
combines value semantics, structured concurrency, inferred effects, explicit authority,
and a query-oriented compiler in source intended to stay small and direct.

Wizzy is experimental, pre-0.1, and available only from repository source; there are no
published release artifacts. Its executable language, runtime, and pre-package foundation
are substantial; capability values, packaging, and the outer library ring are the next
boundary. See [Status](#status), the
[foundation matrix](docs/research/foundation-law-matrix.md), and the historical
[syntax-lock handoff](docs/research/syntax-lock-handoff-2026-08-26.md).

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

- **Immutable by default**: `let` / `var` bindings; mutation is always visible.
- **Value semantics everywhere**: no mutation-at-a-distance, made cheap by
  compiler-optimized reference counting with in-place reuse (the Lean 4 / Koka engine
  under a Swift-like surface).
- **Ordinary failure in types**: `Result` + a `try` prefix; panics remain for bugs.
- **Effects as checked signatures**: the compiler infers rank-1 function effects, checks
  public `uses` contracts, and maintains those clauses through its tooling. Stored
  function effect rows remain v0.3 work.
- **Colorless concurrency on the VM**: any function may suspend; green threads, `spawn` +
  structured `scope`; no `async`/`await` coloring.
- **Compiler-reported authority**: `wzi capabilities` derives a report from compiler
  capture summaries, while `wzi run --allow` enforces a whole-program launch allow-list.
  Capability values, scoped grants, and package approvals remain v0.3 work.
- **Queryable tooling, AI optional**: typed holes, supported incomplete contexts, and
  structured diagnostics share one compiler service. Generated and human edits face the
  same compiler contracts; passing them is not proof of correctness, and no LLM is ever
  needed to parse, compile, or run Wizzy.

The full thesis, goals, and evaluation criteria live in [docs/vision.md](docs/vision.md).

## Status

Wizzy is **pre-0.1**, but Wizzy programs run. Each implementation claim below is backed
by tests in this repository; where a line reports a specification or evidence status
instead, it says so. [STATUS.md](STATUS.md) is the full current picture.

**The original v0.1 implementation checkpoint is held.** A lossless mode-stack lexer, a
resilient event-based parser
(lossless syntax tree plus an arena AST), name resolution and type inference (generics,
closures with escape analysis, UFCS, labelled arguments and defaults, `inout` exclusivity,
match exhaustiveness with witnesses), a tree-walking interpreter with copy-on-write value
semantics, insertion-ordered maps, trapping `Int` arithmetic and Wizzy-level stack traces,
and `wzi fmt`, one canonical style with no options. Programs import project-local modules and
`std.fs` / `std.env` / `std.io` / `std.time` / `std.random`. The v0.1 spec
([docs/spec/](docs/spec/)) and acceptance corpus ([examples/v0.1/](examples/v0.1/)) run
clean. Later accepted syntax and migration work is incorporated; the syntax-lock handoff
is retained as historical evidence.

**The v0.2 semantic foundation and native performance gate are held.** The retained,
source-bound five-sample schema-3 record
[gate-2026-09-02.json](benchmarks/memory/gate-2026-09-02.json), measured 2026-09-02,
holds all seven workloads within 1.5× Go with matching output, exact counters, artifact
identities, and mechanically native hot paths. The deferred-drop drain that task
finalization used to pay in one unbounded step now keeps the scheduler's per-turn budget,
so the memory model no longer contradicts its own accepted law. The package boundary is
the next tranche.

- **Current authority boundaries are checked.** `uses` clauses are inferred across the
  call graph (private clauses checked in both directions, public clauses held as canonical
  authority ceilings) and written for you by `wzi fix`; a bare signature proves authority
  freedom, while the compiler separately derives state, suspension, determinism,
  termination, portability, and uncertainty facts. Higher-order functions forward those
  facts with nothing to write. Authority kinds are nominal declarations (`effect ai`),
  never a compiler-owned list. `wzi effects` shows the tree, `wzi run --allow` rejects
  whole-program authority outside its launch grant, and `wzi merge` resolves the merge
  conflicts machine-written clauses would otherwise cause. This is not yet a package
  capability system or an OS sandbox.
- **Traits are derived.** `Show`, `Eq`, `Ord`, `Hash`, `Data`, and `Copy` come structurally from the shape
  of a type, bounds (`<T: Ord>`) are the only trait syntax, map keys widen to any hashable
  type, and lists sort stably either by their own order or by an exactly-once key callback.
  `Desc(key)` reverses one component without reversing equal-key ties.
- **The bytecode VM is the default backend**: register-based, type-specialised opcodes,
  guest frames as data, held to the tree-walker's exact behaviour on their shared
  non-concurrent subset by a differential gate, down to the text of every panic.
- **Structured concurrency runs.** Green threads with fuel-based preemption, `spawn` and
  `scope` where no task outlives the scope that started it, `Task<T>.join()`, and
  `Channel<T>` with rendezvous and buffered sends. Failure follows Trio: the first child
  panic cancels its siblings, and cancellation reaches even a thread that never blocks.
  Production scheduling is reproducible under controlled inputs, while
  `scope deterministic` statically checks schedule independence across production,
  seeded/PCT simulation, and replay choices.
- **Resources are structurally linear.** `resource` makes uniqueness part of a type's
  public API; aggregates inherit it, partial moves and reassembly are tracked, and
  consuming iteration owns every element. Normal end, named exits, panic, cancellation,
  and process termination share one shielded re-entrant unwind. Cleanup is reverse-order
  and later failures are suppressed without skipping leaves.
- **The compiler is a service.** `wzi serve` answers queries over stdio, `wzi lsp` speaks
  the Language Server Protocol, and `wzi mcp` speaks the Model Context Protocol. All three
  use one compiler query engine; the service and MCP expose the shared catalogue, while
  LSP maps its supported editor operations into that engine. Through the relevant
  frontend, ask for diagnostics with fix-its, the type at a position, what is in scope,
  where a name was written, or what a function here may do. `wzi explain <code>` is the
  long-form answer for a diagnostic, `wzi check --format sarif` feeds CI, `wzi doc` renders a program's `pub`
  `///` documentation (which the LSP also shows on hover), and `wzi repl` is a session
  that is just a program that keeps growing.
- **Rename is semantic and project-wide.** Exact `snake_case`/`UpperCamel` grammar is a
  compile-time rule. The query API and LSP rename resolved declarations across files,
  labels, shorthand, overloads, imports, and module filenames; `wzi fix` uses the same
  validated transaction for canonical migration and commits every staged file or none.
- **`???` is a typed hole**, which arrived early because the queries are what make it worth
  having. It checks as the type that belongs there, warns rather than errors, never
  cascades, and traps with that type if a running program reaches it. Ask `fits` and the
  compiler ranks what would fill it, dropping anything whose effects the enclosing `uses`
  clause would not allow. A cursor is a hole too: ask what belongs at a position and the
  answer comes back whether or not a `???` is written there.
- **Part of the prelude is Wizzy.** `map`, `filter`, and `sort_by_key` are ordinary generic functions in
  a prelude module compiled with every program, not builtins with a hole cut in the
  compiler for them. Their effects are inferred like anything else, and a callback they
  take runs on the Wizzy stack, so it may block, which a builtin's callback could not.
- **The host boundary is one driver.** Both backends use the same production/simulation
  mapping for I/O, environment, filesystem, time, randomness, traces, and process exit.
  The compiler generates and snapshots the exact prelude/primitive inventory, including
  `fs.list_dir`, `io.eprint`, `exit`, and deterministic-scope requirements.
- **Wizzy Core is closed for the shipped language.** Its static/dynamic relation, total
  elaboration, and rule/surface/property index make T1–T7 `specified`; none is claimed
  `argued` or `mechanized`.
- **`inout` threads ownership.** `f(&x)` moves the value out of its place and the writeback
  puts it back, so the caller does not retain a second copy while the callee mutates it.
  Writing through a place threads the same way, uniquifying one hop at a time
  rather than copying the structure. `xs.push(i)` and `xs[i] = v` are linear, where they
  used to be quadratic, the first piece of the memory engine, landed as
  [memory.md](docs/design/memory.md) specifies it. `wzi explain-memory` says what the
  engine decided and, at the end of every report, what it does not decide yet.
- **Authority is computed, not promised.** `wzi capabilities` derives what a program can do
  from its inferred capture summaries (what running it can do, what calling its public API can cause,
  and where each effect comes from) and `wzi run --allow io --allow fs.read` shrinks that
  before `main` starts.

**What is tested.** Every program in `examples/v0.1/` and `examples/v0.2/` lexes, parses
losslessly, checks clean, runs against golden output, passes its test blocks, is already in
canonical format, and carries an effect clause `wzi fix` would not rewrite. Formatting is
idempotent and never changes a program's syntax tree. The two backends are held to
byte-identical output, panic text and stack traces included, except where the
tree-walker refuses outright, which is structured concurrency, and says so. The CLI is
tested the way it is used: a scaffolded project, every command against it three ways
(inside it, by path, and on a single file), and the messages it gives when a file is
missing, has no `main`, or does not check.

**Next.** General Cranelift lowering, the mechanical native-hot-path check, and the retained
performance gate are in place ([raw record and analysis](benchmarks/memory/RESULTS.md)).
Capability values, packaging, and the outer library ring follow them.
See [ROADMAP.md](ROADMAP.md) for the path from v0.1 through self-hosting.

## Getting started

The repository is private and there are no published release artifacts, so the clone
below works for people who have been given access; the public step turns on at the v0.3
package and authority gate ([launch readiness](docs/launch/readiness.md)).

Install [rustup](https://rustup.rs/); the repository selects the exact release toolchain,
and the workspace crates are continuously checked on their declared Rust 1.95 minimum. On
Windows, clone somewhere shallow or run `git config --global core.longpaths true` first:
fixtures are named after
what they prove, the longest path here is 139 characters, and git's default limit of 260
is reached by a deep enough parent directory. Over it, the checkout is silently empty.

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
cargo build --locked
cargo test --locked

# What works today:
cargo run -p wzi -- run examples/v0.1/fizzbuzz.wzi
cargo run -p wzi -- test examples/v0.1/tests.wzi
cargo run -p wzi -- check examples/v0.1/errors.wzi --json
cargo run -p wzi -- build examples/v0.1/hello.wzi --output hello.wzb
cargo run -p wizrun -- hello.wzb
cargo run -p wzi -- new my_project
cargo run -p wzi -- fmt --check examples/v0.1
cargo run -p wzi -- effects examples/v0.1/read_file.wzi
cargo run -p wzi -- fix examples/v0.1/word_count.wzi
cargo run -p wzi -- explain missing-effect
cargo run -p wzi -- capabilities examples/v0.1/word_count.wzi
cargo run -p wzi -- run examples/v0.2/concurrency.wzi
cargo run -p wzi -- run examples/v0.2/resources.wzi
cargo run -p wzi -- doc --private examples/v0.2/traits.wzi -o traits.html
cargo run -p wzi -- explain-memory examples/v0.1/word_count.wzi
cargo run -p wzi -- repl
```

Inside a project scaffolded by `wzi new`, every command works without a file argument:
`wzi run` runs `src/main.wzi`, `wzi test` runs every test block under `src/` and `tests/`,
and `wzi check`, `wzi fmt`, `wzi fix`, `wzi effects`, `wzi doc`, `wzi capabilities` and
`wzi explain-memory` take the whole project. `wzi fmt` takes
no style options: one canonical style, decided once.

`wzi build` currently emits the closed scalar `wizzy.bytecode-v1` format. `wizrun`
executes it without linking the compiler. Unsupported aggregates, resources, generic
signatures, defaults, and concurrency fail explicitly instead of falling back to another
runtime; the exact boundary is documented in
[portable-bytecode.md](docs/design/portable-bytecode.md).

To use Wizzy from an editor, point it at `wzi lsp`; to give an agent the compiler, point it
at `wzi mcp`. Both speak their protocol over stdio and need no configuration.

## Documentation

| Where | What |
| --- | --- |
| [docs/vision.md](docs/vision.md) | Thesis, goals, evaluation criteria, research inspirations |
| [CONSIDERATIONS.md](CONSIDERATIONS.md) | Nonnormative recovery ledger and historical design-review hypotheses; the accepted ADRs and spec override it |
| [docs/os-userland.md](docs/os-userland.md) | Considerations for Wizzy as an operating system's userland; decides nothing, names the forks |
| [docs/spec/](docs/spec/) | The language specification (13 chapters) |
| [docs/decisions/](docs/decisions/) | Accepted decision records and supersessions, with rationale; known unresolved conflicts are indexed by the syntax-lock handoff |
| [docs/design/](docs/design/) | Decided architecture beyond v0.1: memory, effects, authority, concurrency, tooling |
| [docs/formal/](docs/formal/) | Wizzy Core: the typed calculus the surface elaborates into, and what its theorems will be about |
| [docs/research/](docs/research/) | Evidence trail: adversarial reports on every pillar, the 2026-08-24 corpus review, the original-brief audit |
| [examples/v0.1/](examples/v0.1/) | Programs the v0.1 interpreter must run |
| [examples/v0.2/](examples/v0.2/) | Programs exercising v0.2: effects, traits, concurrency, resources |
| [examples/future/](examples/future/) | Design sketches of what is not built yet |
| [ROADMAP.md](ROADMAP.md) | v0.1 → v0.2 → v0.3 → self-hosting |

The compiler library is [crates/wizc](crates/wizc/); the
[crates/wzi](crates/wzi/) CLI, LSP, and MCP frontends are thin clients of its queries.

## Contributing

Contributions are welcome: design feedback, spec defect reports, example programs that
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

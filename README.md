# Wizzy

**Wizzy** (*Wizards Ink*) is a statically typed programming language that gives the
compiler deep knowledge of effects, resources, authority, and concurrency — so humans
write simple code and machines write code safely. The best of Go, Rust, and Python,
readable by humans *and* AI.

Wizzy is in early development. The v0.1 language is fully specified and the Rust
implementation is underway — see [Status](#status).

```wzi
import std.fs

struct Point {
    x: Float
    y: Float
}

fn distance(a: Point, b: Point) -> Float {
    let dx = b.x - a.x
    let dy = b.y - a.y
    sqrt(dx * dx + dy * dy)
}

fn load_names(path: String) -> Result<List<String>, fs.Error>
    uses fs.read
{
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

Wizzy is **pre-0.1**: not yet usable for real programs.

- The v0.1 spec ([docs/spec/](docs/spec/)) and acceptance corpus
  ([examples/v0.1/](examples/v0.1/)) are complete.
- Implementation phase 0 is done: Cargo workspace on a Salsa query spine, a lossless
  mode-stack lexer covering the full lexical spec, structured diagnostics with `--json`,
  and a working `wzi check` (lexical) and `wzi new`. Both example corpora lex clean
  under test.
- Next up: phase 1, the resilient parser. See [ROADMAP.md](ROADMAP.md) for the path
  from v0.1 through self-hosting.

## Getting started

You need a recent stable [Rust toolchain](https://rustup.rs/).

```sh
git clone https://github.com/limbwizard/wizards-ink
cd wizards-ink
cargo build
cargo test

# What works today:
cargo run -p wzi -- check examples/v0.1/01-hello.wzi
cargo run -p wzi -- new my-project
```

`wzi run`, `wzi test`, and `wzi fmt` exist as commands but report which phase delivers
them.

## Documentation

| Where | What |
| --- | --- |
| [docs/vision.md](docs/vision.md) | Thesis, goals, evaluation criteria, research inspirations |
| [docs/spec/](docs/spec/) | The v0.1 language specification (9 chapters) |
| [docs/decisions/](docs/decisions/) | Decision records (ADRs) — every design fork, with rationale |
| [docs/design/](docs/design/) | Decided architecture beyond v0.1: memory, effects, authority, concurrency, tooling |
| [docs/research/](docs/research/) | Adversarial research reports stress-testing every pillar, with sources |
| [examples/v0.1/](examples/v0.1/) | Programs the v0.1 interpreter must run |
| [examples/future/](examples/future/) | Design sketches of post-v0.1 features |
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

# Wizzy — Wizards Ink

**Wizzy** (expanded name: *Wizards Ink*) is a new programming language in the design stage.

> Wizzy is a statically typed language that gives the compiler deep knowledge of effects,
> resources, authority, and concurrency — so humans write simple code and machines write
> code safely. The best of Go, Rust, and Python, readable by humans *and* AI.

- Source extension: `.wzi`
- CLI: `wzi` (`wzi run`, `wzi build`, `wzi test`, `wzi check`, `wzi fmt`, `wzi doc`)
- Implementation language (stage 0): Rust — `cargo build`, then `wzi check`/`wzi new`
  work today (phase 0: lexer + diagnostics + CLI)

## A taste of Wizzy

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

What you're seeing:

- `let` / `var` — immutable by default, mutation always visible
- **Value semantics** — no mutation-at-a-distance, ever
- `try` + `Result` — failure lives in types, never in invisible exceptions
- `uses fs.read` — **effects**: every function's signature tells the whole truth about
  what it can do, and the *tooling* maintains those clauses, not you
- `{name}` — interpolation always works, no `f` prefix to forget
- No `async`, no `await`, no lifetimes, no ownership annotations — the compiler carries
  that burden

## Design pillars

1. **Simple source + sophisticated compiler.** Humans should not prove mundane things the
   compiler can infer; machines should not be trusted with things the compiler can prove.
2. **Value semantics everywhere**, made free by compiler-optimized reference counting with
   in-place reuse (the Lean 4 / Koka engine under a Swift-like surface).
3. **Colorless concurrency.** Any function may suspend; green threads; `spawn` + structured
   `scope`. No function coloring.
4. **Effects and authority as first-class, machine-maintained facts.** Signatures are
   honest contracts; capabilities are plain values; package permissions are computed, not
   promised.
5. **AI-first tooling.** The compiler is a queryable service — typed holes, partial-program
   tolerance, structured diagnostics — but an LLM is *never* required to run Wizzy.

## Repository map

| Path | What's there |
| --- | --- |
| [crates/wizc/](crates/wizc/) | The compiler library (every tool is a thin client of its queries) |
| [crates/wzi/](crates/wzi/) | The CLI |
| [AGENTS.md](AGENTS.md) | Working standards for contributors, human and AI |
| [docs/vision.md](docs/vision.md) | Thesis, goals, evaluation criteria, research inspirations |
| [docs/spec/](docs/spec/) | The v0.1 language specification (9 chapters) |
| [docs/design/](docs/design/) | Decided architecture beyond v0.1: memory, effects, authority, concurrency, resources, compiler, tooling |
| [docs/decisions/](docs/decisions/) | Decision records (ADRs) — every design fork, with rationale |
| [docs/research/](docs/research/) | Deep-research archive: six adversarial reports stress-testing every pillar, with sources |
| [docs/spec-review.md](docs/spec-review.md) | Audit of the original draft brief: 18 defects found and how each was resolved |
| [examples/v0.1/](examples/v0.1/) | Programs the v0.1 interpreter must run |
| [examples/future/](examples/future/) | Design sketches of post-v0.1 features |
| [ROADMAP.md](ROADMAP.md) | v0.1 → v0.2 → v0.3 → self-hosting |
| [CONTRIBUTING.md](CONTRIBUTING.md) | How decisions get made and recorded |

## Status

**v0.1 step 2, phase 0 complete**: Cargo workspace on the decided architecture (Salsa
query spine; the lexer is a tracked query), a lossless mode-stack lexer covering the full
v0.1 lexical spec (interpolation with nested strings, format specs, reserved-token
diagnostics with fix-its), structured diagnostics with `--json`, and `wzi check` /
`wzi new` working. Both example corpora lex clean as CI-tested gates. Next: phase 1, the
resilient parser.

## License

Dual-licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

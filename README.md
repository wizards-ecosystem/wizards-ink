<p align="center">
  <img src="docs/assets/brand/ink-header.png" alt="The Wizard's Ink, home of Wizzy" width="100%">
</p>

# Wizzy

<!-- thesis:start -->
Wizzy is a frontier-first, human-first, evidence-bound programming language. Its job is to turn the strongest applicable results from modern programming-language research into practical leverage: more power, speed, safety, correctness, security, concurrency, and toolability, without making ordinary programmers carry the full complexity of those guarantees by hand. It is broadly applicable, with a center of gravity in durable backend and userland software: long-lived services, command-line tools, compilers, build and package tools, automation, local applications, data systems, and the userland of an operating system.

Readability is not the reason to choose Wizzy. It is a non-negotiable constraint on how Wizzy delivers technical power: the compiler carries the difficult, mechanically checkable reasoning while the programmer-facing model stays small, useful, and predictable. Human engineers receive the complete language, tooling, diagnostics, and documentation without any AI system; rich compiler facts also give coding agents less room to guess. Every claim about what the language guarantees names its evidence, and public wording never outruns the strongest retained evidence.
<!-- thesis:end -->

<!-- status:start -->
Wizzy is **experimental, pre-0.1, source-only, and not for production use.** The workspace version is `0.0.1`, the repository is private, and there are no released toolchain artifacts or published site.

| Fact | State | Evidence |
| --- | --- | --- |
| Program milestone | M0 (law reconciliation) held on 2026-09-06 ([declaration](docs/research/milestone-declarations-2026-09-06.md)); M1 (Foundation repair) in progress; no later milestone is declared held | [ROADMAP.md](ROADMAP.md#program-map) |
| Root capability | A permitted launch hands `fn main(caps: Caps)` an unforgeable root; nothing narrows it below the entry and no standard-library operation takes one, so authority below the entry is still ambient | [ADR-0123](docs/decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md) |
| Self-hosting | Does not exist; `generated/selfhost/` is a rehearsal that runs on both backends, not a compiler that builds the compiler | [readiness record](docs/research/self-hosting-readiness-2026-09-01.md) |
| Packages | Not built: no resolver, lockfile, registry, or build plugins, and no manifest; `wzi new` writes none because nothing would read one | [ROADMAP.md](ROADMAP.md#m2-authority-package-and-interop-vertical-slice) |
| WebAssembly and native | Neither foreign boundary exists; CI compiles `wizc` for `wasm32` as a target only, and the native C-ABI boundary is accepted but unbuilt | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) |
| Multicore | One host thread; the scheduler is single-threaded and schedule-deterministic, which is a property of this scheduler, not a language guarantee | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| Graph domains | Accepted and unbuilt; the ordinary heap stays acyclic and there is no cycle collector | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) |
| Proofs | T1 through T7 are `specified`; none is `argued` or `mechanized` | [formal design](docs/design/formal.md) |
| Release | No toolchain release or deployed site; `wzi` and `wizc` have `0.0.0` name reservations | [registry status](STATUS.md#release-readiness) and [launch readiness](docs/launch/readiness.md#gate-2-public-preview) |
<!-- status:end -->

The [foundation matrix](docs/research/foundation-law-matrix.md) holds the evidence class of
every foundational decision.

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

## What the language does

- **Values do not alias.** Assigning or passing a struct, list, or string is a semantic
  copy, so a mutation is never visible through another name. A function that updates its
  caller's variable declares the parameter `inout` and the caller writes `&place`. The
  compiler infers where a value can be moved or updated in place instead of copied
  (compiler-optimized reference counting with reuse, the Lean 4 and Koka engine under a
  Swift-like surface), and no lifetime or ownership annotation is ever written.
- **Failure is a value.** A fallible function returns `Result<T, E>`; prefix `try`
  returns the `Err` to the caller. Panics are for bugs and are never caught.
- **Effects are checked signatures.** The compiler infers what each function may do
  (`io`, `fs.read`, `net`, and so on) across the whole call graph, checks every `uses`
  clause against that inference, and `wzi fix` writes the clauses so nobody maintains them
  by hand. Effect rows inside stored function types are not built yet.
- **Concurrency is colorless and scoped.** Any function may suspend; there is no `async`
  or `await`. `spawn` starts a green task inside `scope`, and leaving the scope waits for
  its tasks. The bytecode VM runs this on one host thread.
- **Authority is reported and checked.** `wzi capabilities` derives what a program can do
  from the compiler's effect analysis, and `wzi run --allow` refuses a program that needs
  more than the launch grants, before `main` runs. A permitted launch hands `main` a root
  capability; nothing narrows it yet, so this is a whole-program check, not a sandbox.
- **The compiler is a query service.** Diagnostics, typed holes, expected types, ranked
  fits, and rename all come from one compiler model, reachable from the CLI, `wzi serve`,
  `wzi lsp`, and `wzi mcp`. A generated edit faces the same checks as a human one, and
  passing them is not proof of correctness. No LLM is needed to parse, compile, or run
  Wizzy.

The thesis, identity register, and feature subtraction rubric are in
[docs/vision.md](docs/vision.md).

## Status

The block above is copied from [STATUS.md](STATUS.md), the only current-state page, and
changes only there. [ROADMAP.md](ROADMAP.md) holds the program map, M0 to M7, with every
change item in its milestone.

## Getting started

The repository is private and there are no published release artifacts, so the clone
below works for people who have been given access; the public step turns on at the
[public-preview gate](docs/launch/readiness.md#gate-2-public-preview).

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

The public-preview release publishes a portable
[`wizzy-language` skill](skills/wizzy-language/SKILL.md), a curated
[`llms.txt`](https://wizzylang.org/llms.txt), and the complete
[machine-readable export](https://wizzylang.org/llms-full.txt). Install the skill with:

```sh
npx skills add wizards-ecosystem/wizards-ink --skill wizzy-language -g
```

The website links each rendered documentation page to its clean Markdown twin. Released
toolchains use immutable documentation below
`https://wizzylang.org/versions/<toolchain-semver>/`; until the public-preview gate is
promoted, the website URLs above are intentionally not claimed as live.

## Documentation

| Where | What |
| --- | --- |
| [docs/README.md](docs/README.md) | The documentation map: reading paths by task, which file owns which fact, and how a change is routed |
| [docs/vision.md](docs/vision.md) | Thesis, identity register, feature subtraction rubric, research inspirations |
| [docs/os-userland.md](docs/os-userland.md) | Considerations for Wizzy as an operating system's userland; decides nothing, names the forks |
| [docs/spec/](docs/spec/) | The language specification (13 chapters) |
| [docs/decisions/](docs/decisions/) | Accepted decision records and supersessions, with rationale |
| [docs/design/](docs/design/) | Decided architecture beyond v0.1: memory, effects, authority, concurrency, tooling |
| [docs/design/interactions.md](docs/design/interactions.md) | The unified failure-domain table and the cross-feature interaction matrix |
| [docs/formal/](docs/formal/) | Wizzy Core: the typed calculus the surface elaborates into, and what its theorems will be about |
| [docs/research/](docs/research/) | Evidence trail: adversarial reports on every pillar, the 2026-08-24 corpus review, the original-brief audit, and the retired source program with its reconciliation |
| [examples/v0.1/](examples/v0.1/) | Programs the v0.1 interpreter must run |
| [examples/v0.2/](examples/v0.2/) | Programs exercising v0.2: effects, traits, concurrency, resources |
| [examples/future/](examples/future/) | Design sketches of what is not built yet |
| [STATUS.md](STATUS.md) | What is true of this tree today: what is built, what is only specified, what is missing |
| [ROADMAP.md](ROADMAP.md) | The program map M0 to M7 over v0.3, v0.4, v0.5, and 1.0, with every change item in its milestone |
| [GOVERNANCE.md](GOVERNANCE.md) | Who decides before 1.0: proposals, supersession, escalation, releases, security reports |
| [skills/wizzy-language/](skills/wizzy-language/) | Portable agent workflow, version routing, compiler-owned examples, diagnostics, and authority guidance |

The compiler library is [crates/wizc](crates/wizc/); the
[crates/wzi](crates/wzi/) CLI, LSP, and MCP frontends are thin clients of its queries.

## Contributing

Contributions are welcome: design feedback, spec defect reports, example programs that
stress the syntax, and Rust code alike. Start with [CONTRIBUTING.md](CONTRIBUTING.md)
for how decisions get made, and [AGENTS.md](AGENTS.md) for the working standards
(they apply to humans and AI agents equally). [GOVERNANCE.md](GOVERNANCE.md) says who
decides: the language owner is final design authority before 1.0, and public reaction is
evidence, not a vote.

## License and name

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option. Programs you write and compile with `wzi` are yours; compiling is not
redistribution, and the license reaches nothing you build.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual-licensed as above, without any additional terms or conditions. Commits carry a
Developer Certificate of Origin sign-off; there is no contributor license agreement
([CONTRIBUTING.md](CONTRIBUTING.md#license-and-sign-off)).

The code is open. The name is not part of that grant: "Wizzy", "The Wizard's Ink", the
`wzi` command name, and the logo are trademarks, and [TRADEMARK.md](TRADEMARK.md) sets out
what you may do without asking, which is nearly everything, and the one thing reserved,
which is that a fork changing behavior ships under its own name.
[ADR-0141](docs/decisions/0141-the-license-stays-permissive-and-the-name-carries-the-credit.md)
records why the two are separate mechanisms.

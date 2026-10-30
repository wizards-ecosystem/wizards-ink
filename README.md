<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/brand/ink-logo-dark.png">
    <img src="docs/assets/brand/ink-logo.png" alt="The Wizard's Ink, home of Wizzy" width="420">
  </picture>
</h1>

<!-- thesis:start -->
Wizzy is a frontier-first, human-first, evidence-bound programming language. Its job is to turn the strongest applicable results from modern programming-language research into practical leverage: more power, speed, safety, correctness, security, concurrency, and toolability, without making ordinary programmers carry the full complexity of those guarantees by hand. It is broadly applicable, with a center of gravity in durable backend and userland software: long-lived services, command-line tools, compilers, build and package tools, automation, local applications, data systems, and the userland of an operating system.

Readability is not the reason to choose Wizzy. It is a non-negotiable constraint on how Wizzy delivers technical power: the compiler carries the difficult, mechanically checkable reasoning while the programmer-facing model stays small, useful, and predictable. Human engineers receive the complete language, tooling, diagnostics, and documentation without any AI system; rich compiler facts also give coding agents less room to guess. Every claim about what the language guarantees names its evidence, and public wording never outruns the strongest retained evidence.
<!-- thesis:end -->

<!-- status:start -->
Wizzy is **experimental, pre-0.1, source-only, and not for production use.** The workspace version is `0.0.1`, the repository is private, and there are no released toolchain artifacts or published site.

| Fact | State | Evidence |
| --- | --- | --- |
| Program milestone | M0 (law reconciliation) held on 2026-09-06 ([declaration](docs/research/milestone-declarations-2026-09-06.md)); M1 (Foundation repair and the final pre-baseline surface) held on 2026-10-29 at `80cf76c`, declared by the release delegate ([ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md)) ([declaration](docs/research/milestone-declarations-2026-10-29.md)), with the later stages of G-029, G-092, G-110 and G-120 still open; no later milestone is declared held | [ROADMAP.md](ROADMAP.md#program-map) |
| Root capability | A permitted launch hands `fn main(caps: Caps)` an unforgeable root; nothing narrows it below the entry and no standard-library operation takes one, so authority below the entry is still ambient | [ADR-0123](docs/decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md) |
| Self-hosting | Does not exist; `generated/selfhost/` is a rehearsal that runs on both backends, not a compiler that builds the compiler | [rehearsal and checks](generated/README.md#the-self-hosting-rehearsal) |
| Packages | Not built: no resolver, lockfile, registry, or build plugins, and no manifest; `wzi new` writes none because nothing would read one | [ROADMAP.md](ROADMAP.md#m2-authority-package-and-interop-vertical-slice) |
| WebAssembly and native | Neither foreign boundary exists; CI compiles `wizc` for `wasm32` as a target only, and the native C-ABI boundary is accepted but unbuilt | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) |
| Multicore | One host thread; the scheduler is single-threaded and schedule-deterministic, which is a property of this scheduler, not a language guarantee | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| Graph domains | Accepted and unbuilt; the ordinary heap stays acyclic and there is no cycle collector | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) |
| Proofs | T1 through T7 are `specified`; none is `argued` or `mechanized` | [formal design](docs/design/formal.md) |
| Release | Private [progress snapshots](docs/research/progress-release-2026-10-11.md) distribute source and evidence only; no supported toolchain release or deployed site; `wzi`, `wizc`, `wizrt`, and `wizrun` have `0.0.0` name reservations | [registry status](STATUS.md#release-readiness) and [launch readiness](docs/launch/readiness.md#gate-2-public-preview) |
<!-- status:end -->


## Getting started

Access to the private repository is required until the
[public-preview gate](docs/launch/readiness.md#gate-2-public-preview).
Install [rustup](https://rustup.rs/); the checked-in
[rust-toolchain.toml](rust-toolchain.toml) selects the compiler and components.
On Windows, use a shallow checkout path; see
[contributor setup](CONTRIBUTING.md#getting-set-up) for long-path support.

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
cargo build --locked
cargo run -p wzi -- run examples/v0.1/hello.wzi
```

From the repository root, the last command runs this
[program](examples/v0.1/hello.wzi):

```wzi
fn main() uses io {
    print("Hello, Wizzy!")
}
```

It prints `Hello, Wizzy!`. The `uses io` clause declares console I/O; the compiler
checks it against the function body.

For a project with source and tests, follow the
[first-project tutorial](site/src/content/docs/learn/first-project.md).
The [tour](site/src/content/docs/learn/tour.mdx) introduces the language through
complete examples; the [CLI reference](site/src/content/docs/reference/cli.md)
lists commands and defaults.

## What the language does

- **Value semantics:** assigning or passing a value is a semantic copy. Mutation through
  one name never changes another value. An `inout` parameter and `&place` at the call
  site explicitly update the caller's variable; the compiler infers moves and reuse.
- **Errors as values:** fallible functions return `Result<T, E>`. Prefix `try` returns
  an `Err` to the caller; panics are for bugs and are never caught.
- **Checked effects:** the compiler infers what functions may do across calls and checks
  their `uses` clauses. `wzi fix` writes those clauses. Effect rows in stored function
  types are not built yet.
- **Scoped concurrency:** `spawn` starts a green task, a runtime-managed task, inside
  `scope`; leaving the scope waits for its tasks. Any function may suspend, without
  `async` or `await`. The bytecode VM runs tasks on one host thread.
- **Launch authority:** `wzi capabilities` reports inferred effects, and
  `wzi run --allow` refuses a program that exceeds its grant before `main` runs.
  The root capability cannot yet be narrowed below the entry; this whole-program
  check is not a sandbox.
- **Compiler queries:** diagnostics, expected types, typed holes, ranked fits, and rename
  share one compiler model through the CLI, `wzi serve`, `wzi lsp`, and `wzi mcp`.
  Generated edits face the same checks as human edits; passing is not proof of
  correctness. No LLM is needed to parse, compile, or run Wizzy.

`wzi build` and the detached `wizrun` runner support a
[closed scalar bytecode subset](docs/design/portable-bytecode.md). Unsupported language
features fail explicitly. See [STATUS.md](STATUS.md) for implementation boundaries and
[ROADMAP.md](ROADMAP.md#program-map) for accepted work.

## Documentation

Start with the [documentation map](docs/README.md) for reading paths and canonical
sources. The main entry points are:

| Task | Read |
| --- | --- |
| Learn the language | [Tour](site/src/content/docs/learn/tour.mdx), [specification](docs/spec/README.md), [running examples](examples/v0.1/) |
| Understand the design | [Vision](docs/vision.md), [decisions](docs/decisions/README.md), [architecture](docs/design/compiler-architecture.md) |
| Use editors or agents | [Editor setup](site/src/content/docs/guides/editor-setup.md), [agent guide](site/src/content/docs/guides/agents.mdx), [portable skill](skills/wizzy-language/SKILL.md) |
| Contribute or get help | [Contributing](CONTRIBUTING.md), [support](SUPPORT.md), [security reporting](SECURITY.md) |

The website and its machine-readable documentation are built from this repository.
[site/README.md](site/README.md) explains local preview and release exports.

## Contributing

Bring a compiler defect, a spec ambiguity, an example that exposes a design problem,
or an implementation of an accepted roadmap item. Read
[CONTRIBUTING.md](CONTRIBUTING.md) and the shared [working standards](AGENTS.md).
[Governance](GOVERNANCE.md) defines the owner's decision and release authority.

## License and name

Wizzy is licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your
option. Source you write is yours, and compiling it with `wzi` is not redistributing
Wizzy. The licenses attach to copies of Wizzy's own code, so redistributing the toolchain,
or a program that contains a copy of its runtime, is subject to the license you take for
that copy; [TRADEMARK.md](TRADEMARK.md#what-the-licenses-require) names the conditions
redistributors most often miss.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual-licensed as above, without any additional terms or conditions. Each commit needs a
[DCO sign-off](CONTRIBUTING.md#license-and-sign-off); there is no contributor license
agreement.

The [trademark policy](TRADEMARK.md) governs "Wizzy", "The Wizard's Ink", the `wzi`
command name, and the logo. Descriptive use is permitted; a behavior-changing fork
ships under its own name. [ADR-0141](docs/decisions/0141-the-license-stays-permissive-and-the-name-carries-the-credit.md)
records the licensing and naming decision.

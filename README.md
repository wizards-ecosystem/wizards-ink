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
| Program milestone | M0 (reconciling the accepted decisions, the spec and the roadmap) held at `57a1d77` ([declaration](docs/declarations/m0.md)); M1 (compiler repairs and the last language surface before the Foundation Baseline) held at `80cf76c`, declared under [ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md) ([declaration](docs/declarations/m1.md)), with the later stages of four continuing roadmap rows (G-029, G-092, G-110 and G-120) still open; M2 (authority, packages and interop) held at `6af4707` on the Linux reference host, declared under [ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md) ([declaration](docs/declarations/m2.md)), with its Windows and macOS clauses moved to G-139; no later milestone is declared held | [ROADMAP.md](ROADMAP.md#program-map) |
| Root capability | A permitted launch hands `fn main(caps: Caps)` an unforgeable root, and `std.fs`, `std.env`, `std.time`, `std.random`, `std.io`, `std.process`, `std.net` and `std.secrets` narrow it into capability values that their operations take; the ambient forms of those operations remain, so a program that takes no `Caps` is still ambient, and only a dependency's public functions are refused ambient authority | [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md) |
| Self-hosting | Does not exist; `generated/selfhost/` is a rehearsal that no test runs at present, not a compiler that builds the compiler | [rehearsal and checks](generated/README.md#the-self-hosting-rehearsal) |
| Packages | Held on Linux with M2: `wzi.toml`, minimal-version resolution, `wzi.lock`, a directory registry with signed provenance, the install diff with `allow`, `warn` and `deny` policy, and build plugins that run in a declared sandbox; the registry is a local directory, nothing fetches over a network, and no Windows or macOS run exists | [chapter 14](docs/spec/14-packages.md) |
| WebAssembly and native | A Wizzy program instantiates Wasm components and calls native C-ABI libraries through declared bindings, on the VM and on Linux only, held with M2; nothing emits Wasm from Wizzy (CI type-checks `wizc` for `wasm32` with `cargo clippy` and generates no code), a native aggregate by value is refused, and opaque native code is full-authority-equivalent | [chapter 15](docs/spec/15-foreign-boundaries.md) |
| Multicore | One host thread; the scheduler is single-threaded and reproducible under controlled inputs, which is a property of this scheduler, not a language guarantee | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| Graph domains | Accepted and unbuilt; the ordinary heap stays acyclic and there is no cycle collector | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) |
| Proofs | T1 through T7 are `specified`; none is `argued` or `mechanized` | [formal design](docs/design/formal.md) |
| Release | Private [progress snapshots](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/progress-release-2026-10-11.md) distribute source and evidence only; no supported toolchain release or deployed site; `wzi`, `wizc`, `wizrt`, and `wizrun` have `0.0.0` name reservations | [registry status](STATUS.md#release-readiness) and [launch readiness](docs/launch/readiness.md#gate-2-public-preview) |
<!-- status:end -->

Versions name gates, not maturity. Gate versions start at `v0.3`; `v0.1` and `v0.2` are only
the names of earlier language surfaces and their example corpora, so this tree runs those
surfaces while the toolchain is pre-0.1. [STATUS.md](STATUS.md) explains versions, milestones
and G-numbers.

## Getting started

Access to the private repository is required until the
[public-preview gate](docs/launch/readiness.md#gate-2-public-preview).
Install [rustup](https://rustup.rs/); the checked-in
[rust-toolchain.toml](rust-toolchain.toml) selects the compiler and components.
You also need Git and a system linker. Read your system's line before you run the rustup
installer, because on Windows it asks about the linker. On each system, the linker comes from:

- **Linux:** `cc` from your distribution's `build-essential` or `gcc` package. Without it,
  `cargo build --locked` stops with ``error: linker `cc` not found``; install it and run the
  command again.
- **Windows:** the `x86_64-pc-windows-gnu` host, the route every retained Windows run used.
  On a machine with no Visual Studio, `rustup-init` first offers the Visual C++ prerequisites:
  choose option 3, "Don't install the prerequisites". At its next menu choose "Customize
  installation" and give `x86_64-pc-windows-gnu` as the default host. If rustup is already
  installed, run `rustup set default-host x86_64-pc-windows-gnu`. That host's toolchain ships
  its own linker, so nothing else is needed. The MSVC host needs the build tools the rustup
  installer offers, and it has not been run. Without them the failure should name `link.exe`; under Git Bash that
  name is Git's own `link` command, so expect ``linking with `link.exe` failed``.
- **macOS:** `xcode-select --install`, which opens an installer that must finish before you
  build. macOS has never been exercised. Without the Command Line Tools, expect
  ``linking with `cc` failed`` with `xcrun: error: invalid active developer path`, or an
  install dialog.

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

The rest of the documentation runs `wzi` by name. To put it on your `PATH`, run this from
the repository root:

```sh
cargo install --path crates/wzi --locked
```

It builds in release mode and copies `wzi` to `~/.cargo/bin`, which rustup adds to `PATH`;
`wzi --version` then prints `wzi 0.0.1`. Do not run `cargo install wzi`: that name on
crates.io is an empty placeholder.

For a project with source and tests, follow the
[first-project tutorial](site/src/content/docs/learn/first-project.md).
The [tour](site/src/content/docs/learn/tour.mdx) introduces the language through
short programs in [examples/site/](examples/site/), each with the command that runs it; the
[CLI reference](site/src/content/docs/reference/cli.md) lists commands and defaults.

Pages under `site/src/content/docs/` are written for the built site, which is not published.
Read in the repository, their relative links are site routes that do not resolve here, and a
tag such as `<WizzyExample name="intro" />` stands for `examples/site/intro.wzi`
(`typed_hole` is in `examples/site/diagnostics/`). The commands on those pages work as
written wherever the toolchain builds, which has not been shown on macOS or on the MSVC
Windows host. For the rendered pages and working links, run the
[local site preview](site/README.md#local-development).

## What the language does

Each paragraph names its evidence class from the vocabulary in the
[formal design](docs/design/formal.md#evidence-classes): `implemented` means the behavior
exists in this source and `tested` means retained executable evidence checks it in the
stated scope. Neither is a proof.

**Value semantics.** Assigning or passing a value is a semantic copy. Mutation through
one name never changes another value. An `inout` parameter and `&place` at the call
site explicitly update the caller's variable; the compiler infers moves and reuse, and
copy-on-write sharing does not change what a program means. `tested` by checker, VM and
native-tier tests.

**Errors as values.** Fallible functions return `Result<T, E>`. Prefix `try` returns
an `Err` to the caller; panics are for bugs and are never caught. `implemented`: the
language has no construct that catches a panic.

**Checked effects.** An effect is a kind of authority a function may exercise, such as `io`
for the console or `fs.read` for reading files. The compiler infers each function's effects
across calls and checks its `uses` clause, the list of effects it permits. `wzi fix` writes
those clauses. A function type that is stored or returned also carries an effect row, the
set of effects a call through it may exercise; `wzi fix` does not write rows. By-value and
`read` parameter callbacks stay polymorphic in what they capture, and an `inout` function slot
has a fixed row. `tested`.

**Scoped concurrency.** `spawn` starts a green task, a lightweight thread that Wizzy's
runtime schedules, inside `scope`; leaving the scope waits for its tasks, except under a
deadlock, when a task that cannot run passes to the scope above. Any function may
suspend, without `async` or `await`. The bytecode VM runs tasks on one host thread. `tested`
on the VM.

**Launch authority.** `wzi capabilities` reports inferred effects, and
`wzi run --allow` refuses a program that exceeds its grant before `main` runs. A permitted
launch hands `fn main(caps: Caps)` the root capability, a value no program can construct
that stands for the authority the entry was checked to need. Standard-library modules narrow it
into capability values their operations take; the ambient forms remain, a child process runs with
host authority, and none of this is an OS sandbox. `tested` on Linux.

**Compiler queries.** Diagnostics, expected types, typed holes, ranked fits, and rename
share one compiler model through the CLI, `wzi serve`, `wzi lsp`, and `wzi mcp`. A typed hole
is `???`, an expression not written yet, which the compiler checks as the type its position
needs; fits are the expressions the compiler ranks as candidates to fill it, and a fit is not
a correctness guarantee. Generated edits face the same checks as human edits; passing is not
proof of correctness. No LLM is needed to parse, compile, or run Wizzy. `tested` at the
protocol scope of each frontend.

**Engines.** `wzi run`, `wzi test` and the REPL execute on the bytecode VM, so a program
runs at VM speed today. Native code is planned as ahead of time: `wzi build` is to produce a
standalone executable, which is not built ([ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md)). The Cranelift lowering behind that plan is
`tested` against the VM, and only tests and benchmark runners reach it.

`wzi build` compiles a [closed scalar subset](docs/design/portable-bytecode.md) of Wizzy
(integers, booleans, strings, unit, direct calls and console output) to a versioned bytecode
image, and `wizrun`, a runner that does not link the compiler, executes it. Anything outside
the subset, such as aggregates, resources and concurrency, fails explicitly. `tested`. See
[STATUS.md](STATUS.md) for implementation boundaries and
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

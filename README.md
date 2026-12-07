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

## Status

Wizzy is **experimental, source-only, and not for production use.** The workspace version in
[Cargo.toml](Cargo.toml) is the Foundation Baseline candidate, language level `2026`; the
repository is private, and there is no released toolchain and no published site.
[STATUS.md](STATUS.md) owns what holds and where each part stops, and
[ROADMAP.md](ROADMAP.md#program-map) owns what comes next.

## Run it

You need Git, [rustup](https://rustup.rs/) and a system linker; the checked-in
[rust-toolchain.toml](rust-toolchain.toml) selects the compiler.
[Contributor setup](CONTRIBUTING.md#getting-set-up) covers the linker on each system.

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
cargo install --path crates/wzi --locked
```

That builds `wzi` in release mode and copies it to `~/.cargo/bin`. Do not run
`cargo install wzi`: that name on crates.io is an empty placeholder. Then start a project:

```sh
wzi new demo
cd demo
wzi run
wzi test
```

`wzi new` writes `wzi.toml`, `src/main.wzi`, `tests/main_test.wzi`, an `AGENTS.md` and a `CLAUDE.md`. The program
is:

```wzi
pub fn greeting() -> String {
    "Hello, Wizzy!"
}

fn main() uses io {
    print(greeting())
}
```

`wzi run` prints `Hello, Wizzy!` and `wzi test` reports `1 passed; 0 failed`. The `uses io`
clause declares console I/O, and the compiler checks it against the function body.
`wzi --help` lists every command; the [CLI reference](site/src/content/docs/reference/cli.md)
describes them.

## What works today

The compiler checks that values never alias, that failures are handled or propagated, that
tasks stay inside the `scope` that started them, and that a launch grants every effect the
program needs before `main` runs. Programs run on the bytecode VM on one host thread; the native
tier, directory-registry packages and foreign bindings are `tested` on Linux. None of this is an
operating-system sandbox: the ambient forms (`fs.read_text(path)`) still reach the host, and
native code and child processes hold the process's authority. [STATUS.md](STATUS.md) states each
fact with its evidence class and its limits.

## Where things live

| Path | What it holds |
| --- | --- |
| `crates/wizc` | The compiler library: parser, checker, bytecode VM, native tier, package and foreign-boundary code, and the queries every frontend uses |
| `crates/wizir` | WIR-M's vocabulary, which the compiler and the runtimes share; it depends on nothing |
| `crates/wzi` | The `wzi` command: CLI, language server, MCP server and `serve` |
| `crates/wizrt`, `crates/wizrun`, `crates/wizrt-target-witness` | The `no_std` runtime for portable bytecode, its detached runner and an allocation-only target that qualifies its seam |
| `crates/wizcore` | Wizzy Core as a machine that runs: the reference oracle the corpus checks the engines against |
| `compiler` | The compiler written in Wizzy: lexer, parser, formatter, loader, declarations and the body pass, measured against stage 0 by dump |
| `editors/vscode` | The Visual Studio Code extension: highlighting grammar and `wzi lsp` client |
| `docs/spec` | The language specification |
| `docs/decisions` | One record per design decision; the records are law |
| `docs/design` | Decided architecture |
| `docs/declarations` | One page per milestone, naming the revision and the evidence that holds it |
| `examples` | Programs the test corpus runs, with their expected output |
| `evals` | Larger programs that press on the language: the algorithm comparison suite, the package and interop application, the backend artifact store |
| `benchmarks` | Runtime, memory and compiler-scale measurements |
| `fuzz` | Fuzz targets and seeds |
| `scripts` | When each check runs (`verify.py`), the CI jobs (`check.py`) and the release tools |
| `site` | The documentation site, built from this repository and not published |
| `skills` | The portable agent skill for writing Wizzy |

The [documentation map](docs/README.md) names the file that owns each kind of fact. To learn the
language, read [Writing Wizzy](docs/wizzy.md), then the [specification](docs/spec/README.md)
for the exact rules; pages under `site/src/content/docs/` are written for the
built site, so read in the repository their relative links are site routes.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) and the [working standards](AGENTS.md).
`python scripts/verify.py land` runs the check every landing must pass.
[Governance](GOVERNANCE.md) defines the owner's decision and release authority;
[SUPPORT.md](SUPPORT.md) and [SECURITY.md](SECURITY.md) say where to ask and how to report.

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

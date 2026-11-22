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

Wizzy is **experimental, source-only, and not for production use.** The workspace version is
`0.3.0`, the Foundation Baseline candidate; the repository is private, and there is no released
toolchain and no published site.

Three milestones are declared held: M0 (the accepted decisions, the spec and the roadmap
reconciled), M1 (compiler repairs and the last language surface before the Foundation Baseline)
and M2 (authority, packages and interop), the last on one Linux x86-64 host. Windows and macOS
have not run the M2 work. [STATUS.md](STATUS.md) owns what holds and where each
part stops, and [ROADMAP.md](ROADMAP.md#program-map) owns what comes next.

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

`wzi new` writes `wzi.toml`, `src/main.wzi`, `tests/main_test.wzi` and an `AGENTS.md`. The program
is:

```wzi
fn main() uses io {
    print("Hello, Wizzy!")
}
```

`wzi run` prints `Hello, Wizzy!` and `wzi test` reports `1 passed; 0 failed`. The `uses io`
clause declares console I/O, and the compiler checks it against the function body.
`wzi --help` lists every command; the [CLI reference](site/src/content/docs/reference/cli.md)
describes them.

## What works today

Each paragraph names its evidence class from the
[formal design](docs/design/formal.md#evidence-classes): `implemented` means the behavior exists
in this source, and `tested` means retained executable evidence checks it in the stated scope.
Neither is a proof.

**Value semantics.** Assigning or passing a value is a semantic copy, and mutation through one
name never changes another value. An `inout` parameter and `&place` at the call site update the
caller's variable explicitly. The compiler infers moves and reuse, and copy-on-write sharing does
not change what a program means. `tested`: corpus programs run the behavior on the VM and the native
tier, and a `check-fail` program pins each refusal it rests on, such as `exclusivity`,
`escaping-capture` and `use-after-move`. For Wizzy Core the same statement is `argued` in
[the argued cases](docs/formal/arguments.md), with the M3 audit's repairs made
([status](STATUS.md)), and that the two engines implement Core's sharing is `assumed`.

**Errors as values.** Fallible functions return `Result<T, E>`, and prefix `try` returns an `Err`
to the caller. Panics are for bugs and are never caught. `implemented`: the language has no
construct that catches a panic.

**Checked effects.** An effect is a kind of authority a function may exercise, such as `io` for
the console or `fs.read` for reading files. The compiler infers each function's effects across
calls and checks its `uses` clause; `wzi fix` writes those clauses. `tested`.

**Capabilities and launch authority.** `wzi capabilities` reports what a program can do, and
`wzi run --allow` refuses a program that exceeds its grant before `main` runs. Native code is not
confined by any grant, so a restricted launch runs a program that reaches a native binding, trusted or
opaque, only when `--allow native:<module>.<binding>` names the binding. A permitted launch
hands `fn main(caps: Caps)` the root capability, a value no program can construct. The standard
modules for files, environment, clocks, randomness, the console, processes, the network and
secrets narrow it into capability values that their operations take. The ambient forms of those
operations remain, a child process runs with host authority, and none of this is an OS sandbox.
`tested` on Linux; that a program exercises only the authority its summary names and that
capability values cannot be forged, widened, used after revocation or exercised by another task
unless handed over as `Delegated` is `argued` for Wizzy Core, under the premises
[the argument](docs/formal/arguments.md#law-1-authority-and-manifest-soundness) names, with the M3
audit's repairs to that argument made ([status](STATUS.md)).

**Scoped concurrency.** `spawn` starts a green task, a lightweight thread the runtime schedules,
inside a `scope`; leaving the scope waits for its tasks. Any function may suspend, without `async`
or `await`. `supervise` runs a body as a fault domain: a panic inside it ends that body, runs its
cleanup and returns a structured outcome to the supervisor. Tasks run on one host thread.
`tested` on the VM.

**Packages.** A project is a directory with a `wzi.toml`. `wzi add` and `wzi update` resolve
minimal versions into `wzi.lock`, `wzi publish` signs a release into a directory registry, and an
install shows what authority, native code and build steps a dependency adds, under an `allow`,
`warn` or `deny` policy. A build plugin's Wizzy code runs in a declared sandbox; a tool it starts,
such as a C compiler, is a child process with host authority, and the build says so. The registry is
a local directory; nothing fetches over a network. `tested` on Linux.

**Foreign code.** A Wizzy program calls native C-ABI libraries through declared bindings and
instantiates WebAssembly components, each reach labeled with its evidence class. Opaque native
code has the full authority of the process, and Wizzy does not emit WebAssembly. `tested` on
Linux.

**Compiler queries.** Diagnostics, expected types, typed holes, ranked fits and rename share one
compiler model through the CLI, `wzi serve`, `wzi lsp` and `wzi mcp`. A typed hole is `???`, an
expression not written yet, which the compiler checks as the type its position needs. Generated
edits face the same checks as human edits, and passing them is not proof of correctness. No LLM
is needed to parse, compile or run Wizzy. The language server's hover, completion, definition,
diagnostics and fix-it code action and one MCP tool call are `tested`; the other queries, rename,
`wzi serve` and MCP version negotiation are `implemented`.

**Engines.** `wzi run`, `wzi test` and the REPL execute on the bytecode VM, so a program runs at
VM speed today. A Cranelift native tier is `tested` against the VM and reached only by tests and
benchmark runners; a standalone native executable is planned and not built
([ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md)). `wzi build` compiles a
[closed scalar subset](docs/design/portable-bytecode.md) to a versioned bytecode image that
`wizrun` executes without the compiler, and refuses anything outside that subset. `tested`.

## Where things live

| Path | What it holds |
| --- | --- |
| `crates/wizc` | The compiler library: parser, checker, bytecode VM, native tier, package and foreign-boundary code, and the queries every frontend uses |
| `crates/wzi` | The `wzi` command: CLI, language server, MCP server and `serve` |
| `crates/wizrt`, `crates/wizrun` | The `no_std` runtime for portable bytecode and its detached runner |
| `crates/wizcore` | Wizzy Core as a machine that runs: the reference oracle the corpus checks the engines against |
| `docs/spec` | The language specification |
| `docs/decisions` | One record per design decision; the records are law |
| `docs/design` | Decided architecture |
| `docs/declarations` | One page per milestone, naming the revision and the evidence that holds it |
| `examples` | Programs the test corpus runs, with their expected output |
| `evals` | Larger programs that press on the language: the algorithm comparison suite, the package and interop application, the backend artifact store |
| `benchmarks` | Runtime, memory and compiler-scale measurements |
| `fuzz` | Fuzz targets and seeds |
| `scripts` | The check tiers (`check.py`, `nightly.py`), the release tools, and the lane and task-contract checks |
| `site` | The documentation site, built from this repository and not published |
| `skills` | The portable agent skill for writing Wizzy |

The [documentation map](docs/README.md) names the file that owns each kind of fact. To learn the
language, start with the [tour](site/src/content/docs/learn/tour.mdx) and the
[specification](docs/spec/README.md); pages under `site/src/content/docs/` are written for the
built site, so read in the repository their relative links are site routes.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) and the [working standards](AGENTS.md).
`python scripts/check.py` runs the checks every commit must pass.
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

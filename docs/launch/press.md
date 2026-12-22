# Press and evidence

Facts for anyone writing about Wizzy. Each claim links to the program, test or record behind it, and
the limits are on the same page. Wording comes from the [claims matrix](claims.md); a
sentence that is not on either page is not a claim the project makes.

## Facts

| Question | Answer |
| --- | --- |
| What is it? | Wizzy is an experimental programming language for backend and userland software: services, command-line tools, compilers and build tools |
| What do the names mean? | Wizzy is the language, `wzi` is its command, `.wzi` is its file extension, and The Wizard's Ink is the project's home |
| What is it for in one sentence? | The [thesis](../vision.md#the-thesis), quoted whole |
| Is it ready to use? | No. It is experimental and not for production, and nothing is promised between development commits ([versioning](../../site/src/content/docs/project/versioning.md)) |
| When did it start? | The repository's history begins on 2026-08-23 |
| Who runs it? | One maintainer decides, under [GOVERNANCE.md](../../GOVERNANCE.md) |
| What licence? | [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option; the names and the logo have a [separate policy](../../TRADEMARK.md) |
| What does it run on? | Prebuilt archives are for x86-64 Linux only ([ADR-0244](../decisions/0244-the-first-preview-offers-x86-64-linux-only.md)). Other systems build from source |
| Where can I try it? | [Evaluate Wizzy in ten minutes](../evaluate.md), with no account |
| Whom do I ask? | Open an [issue](https://github.com/wizards-ecosystem/wizards-ink/issues/new). There is no press address |

## Claims and their evidence

The evidence words are defined in [design/formal.md](../design/formal.md#evidence-classes):
`tested` means a test shows the behaviour on named inputs, and `implemented` means the code exists
without that.

| Claim | Evidence |
| --- | --- |
| Values copy by default, and `inout` is the one way to change a caller's variable | `tested`: [refusal programs](../../crates/wizc/tests/programs/refusals/) |
| A task ends before its `scope` does, and what it holds is closed | `tested` on the VM: [supervise.rs](../../crates/wizc/tests/supervise.rs), [host_files.rs](../../crates/wizc/tests/host_files.rs) |
| The compiler infers what authority a program uses, and a launch that grants less is refused before `main` | `tested` on one Linux host: [cli.rs](../../crates/wzi/tests/cli.rs) |
| A package holds only the narrowed capabilities it is handed | `tested` on one Linux host: [package_interop.rs](../../crates/wzi/tests/package_interop.rs) |
| A dependency update that gains authority is shown for review | `tested` on one Linux host with a directory registry: [package_diff.rs](../../crates/wzi/tests/package_diff.rs) |
| Whole programs compile ahead of time to native code | `tested` against the VM: [differential.rs](../../crates/wizc/tests/differential.rs) |
| Editors and tools can ask the compiler for diagnostics, types and the values that fit a hole | `implemented`, with the language server and part of the queries `tested`: [saved sessions](../evaluate.md#ask-the-compiler) |
| The compiler written in Wizzy handles a subset of programs that includes its own source | `tested` against the Rust compiler: [reproducing the compiler](../design/compiler-architecture.md#reproducing-the-compiler) |

Measurements are in the [memory results](../../benchmarks/memory/RESULTS.md) and the
[scale results](../../benchmarks/scale/RESULTS.md), with the machine, the commit and every row,
slower ones included. Quote a ratio only with those.

## How the parts connect

![Source goes through the query compiler, which infers effects and authority; package approval and the launch check that authority before the program runs on the VM or as native code, and tools ask the same compiler](../assets/architecture.svg)

## Limits to repeat with any claim

- No theorem is machine-checked. Some properties are argued on paper
  ([STATUS.md](../../STATUS.md#known-defects-and-limitations) and the
  [argued cases](../formal/arguments.md)).
- The authority checks are not an operating-system sandbox. A child process runs with the host's
  authority, and a program that takes no `Caps` is still ambient.
- The package registry is a local directory. Nothing is fetched over a network.
- One host thread runs all tasks.
- Rust code still verifies the Wizzy compiler's output, generates native code, links and runs
  programs, and a build from source installs the Rust compiler, so Wizzy is not self-hosted.
- None of the ideas is new on its own. The [vision](../vision.md#research-inspirations) names where
  each comes from.

The [claims matrix](claims.md#claims-forbidden-until-evidence-changes) lists sentences that are false
today. The [logo files](../assets/brand/) may be used to refer to the project under the
[trademark policy](../../TRADEMARK.md).

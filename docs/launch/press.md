# Press and evidence

Facts for anyone writing about Wizzy. Each claim links to the program, test or record behind it.
Wording comes from the [claims matrix](claims.md).

## Facts

| Question | Answer |
| --- | --- |
| What is it? | Wizzy is a programming language for backend and userland software: services, command-line tools, compilers and build tools |
| What do the names mean? | Wizzy is the language, `wzi` is its command, `.wzi` is its file extension, and The Wizard's Ink is the project's home |
| What is it for in one sentence? | The [thesis](../vision.md#the-thesis), quoted whole |
| How do I get it? | Build the toolchain from source ([installation](../../site/src/content/docs/learn/installation.md)) |
| What does it do today? | [STATUS.md](../../STATUS.md) lists every capability with its evidence |
| When did it start? | The repository's history begins on 2026-08-23 |
| Who runs it? | One maintainer decides, under [GOVERNANCE.md](../../GOVERNANCE.md) |
| What licence? | [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option; the names and the logo have a [separate policy](../../TRADEMARK.md) |
| What does it run on? | [Source builds](../../STATUS.md) run on x86-64 Linux, Windows 11, Windows Server 2025 and macOS 26 on Apple silicon. The release archives and standalone linker target x86-64 Linux. |
| Where can I try it? | [Evaluate Wizzy in ten minutes](../evaluate.md), with no account |
| Whom do I ask? | Open an [issue](https://github.com/wizards-ecosystem/wizards-ink/issues/new) |

## Claims and their evidence

The evidence words are defined in [design/formal.md](../design/formal.md#evidence-classes):
`tested` means a test shows the behaviour on named inputs, and `implemented` means the code exists.

| Claim | Evidence |
| --- | --- |
| Values copy by default, and `inout` is the one way to change a caller's variable | `tested`: [refusal programs](../../crates/wizc/tests/programs/refusals/) |
| A task ends before its `scope` does, and what it holds is closed | `tested` on the VM: [supervise.rs](../../crates/wizc/tests/supervise.rs), [host_files.rs](../../crates/wizc/tests/host_files.rs) |
| The compiler infers what authority a program uses, and a launch that grants less is refused before `main` | `tested` on Linux: [cli.rs](../../crates/wzi/tests/cli.rs) |
| A package holds only the narrowed capabilities it is handed | `tested` on Linux: [package_interop.rs](../../crates/wzi/tests/package_interop.rs) |
| A dependency update that gains authority is shown for review | `tested` on Linux with a directory registry: [package_diff.rs](../../crates/wzi/tests/package_diff.rs) |
| Whole programs compile ahead of time to native code | `tested` against the VM: [differential.rs](../../crates/wizc/tests/differential.rs) |
| Editors and tools can ask the compiler for diagnostics, types and the values that fit a hole | `implemented`, with the language server and part of the queries `tested`: [saved sessions](../evaluate.md#ask-the-compiler) |
| The compiler written in Wizzy handles a subset of programs that includes its own source | `tested` against the Rust compiler: [reproducing the compiler](../design/compiler-architecture.md#reproducing-the-compiler) |

The [native memory results](../../benchmarks/memory/RESULTS.md) compare seven workloads with Go.
Go was faster on six workloads. Wizzy was faster on shared copy-on-write.
The [linked native results](../../benchmarks/LINKED_RESULTS.md) time 19 standalone
workloads built by the self-hosted compiler. Rust was faster on all eight workloads
paired with the bytecode VM in the [runtime results](../../benchmarks/runtime/RESULTS.md).
The [compiler results](../../benchmarks/scale/RESULTS.md) measure editor operations on
three projects of more than a million lines each. See the [method](../../benchmarks/README.md)
for the machine and sample counts. Quote a ratio with its workload, host and full table.

## How the parts connect

![Source goes through the query compiler, which infers effects and authority; package approval and the launch check that authority before the program runs on the VM or as native code, and tools ask the same compiler](../assets/architecture.svg)

## Technical facts

- The compiler and the runtime enforce authority inside the process. A child process and an allowed
  native library run with the host's authority.
- The package registry is a directory, and a locked project rebuilds offline.
- Green tasks share one host thread and no mutable state.
- Two Wizzy compilers exist, one in Rust, which a source build installs, and one in Wizzy. Both use
  the same Rust code to verify images, generate native code and link.
- The core laws are argued on paper, case by case ([argued cases](../formal/arguments.md)).
- Wizzy's contribution is the combination of its ideas. The [vision](../vision.md#research-inspirations)
  names where each comes from.

The [claims matrix](claims.md#check-these-against-the-record) lists sentences that say more than the
record does. The [logo files](../assets/brand/) may be used to refer to the project under the
[trademark policy](../../TRADEMARK.md).

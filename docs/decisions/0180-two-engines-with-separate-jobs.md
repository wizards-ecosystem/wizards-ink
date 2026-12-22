# ADR-0180: Two engines with separate jobs

- Status: accepted
- Date: 2026-11-02
- Amends: [ADR-0086](0086-native-execution-holds-the-performance-gate.md) in where native execution
  reaches a program, [ADR-0107](0107-native-optimization-follows-pointwise-proofs-and-ownership.md) in
  how long its rules at the VM boundary apply, and
  [ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md) in what `wzi build` will emit
- Extends: [ADR-0012](0012-generics-in-v01.md) (the executable is monomorphized as
  that record decided)
- Amended by: [ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md) in when
  decision 5's tree walker goes; [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) in items 2, 3 and 8

## Problem

Wizzy had three executors and no plain answer to what `wzi run` should use. The tree walker was a
flag on `wzi run` and `wzi test`. The bytecode VM was the default. The Cranelift native tier compiled
hot regions inside a VM run, and no command switched it on, so ADR-0086's plan left open whether it
would become the engine behind `wzi run`.

So the tier was tried there. These numbers are information under
[ADR-0176](0176-performance-numbers-are-information-not-doors.md), from one machine: the laptop, Intel
Core i7-10510U, under other load, at `71d31cc4` with a scratch patch that switched the tier on. Of the
130 qualified LeetCode programs:

| Result with the tier on | Programs |
| --- | --- |
| Faster than the VM | 3 |
| Slower, with a median of 2.78 times the CPU time | 81 |
| Past a 120 s limit, of which the VM finished 36 | 39 |
| Past 6 GB of memory | 5 |
| Panicked, both since fixed at their causes | 2 |

On the same machine, five of the seven memory benchmarks ran 6 to 9 times faster than the VM.

Both results are true for one reason. The tier compiles every eligible body up front, which took 135
to 158 ms even for hello world, and a generic operation hops back to the VM, 32,349 times in LC1. A
benchmark that spends its life in one concrete loop repays that cost, and a short program full of
generic calls never does. The cost comes from compiling at launch and from generic code without a
native form, and the lowering itself is not what is slow.

## Program

[`benchmarks/memory/`](../../benchmarks/memory/README.md) holds the seven workloads, and
[`evals/leetcode/qualification.json`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/evals/leetcode/qualification.json) holds the 130 programs.
ROADMAP.md's self-hosting line, `wzi build compiler.wzi`, is the program that needs an executable:
a compiler that builds itself has to be something a machine can run without `wzi`.

## Decision

**The VM runs programs during development, and native code is what `wzi build` will ship. They are
separate jobs, and neither engine sits inside the other.**

1. **The VM.** It runs `wzi run`, the REPL and `wzi test`. `wzi run` stays at VM speed until the
   ahead-of-time row lands, and nothing here makes it faster.
2. **Native is ahead of time.** `wzi build` will produce a standalone executable, monomorphized as
   ADR-0012 decided, reusing today's Cranelift lowering. Runtime helpers replace the VM fallbacks, and
   tasks are part of the row. None of this is built. `wzi build` still emits the portable image of
   ADR-0114.
3. **No tiering work.** Today's hot-region tier stays reachable only from tests and from the benchmark
   and allocation runners that link the library, until the row replaces it.
4. **A direction, not a commitment.** Once native compilation is fast and cached, `wzi run` can use
   it the way `go run` does. A decision point records this, and no row owns it.
5. **The tree walker leaves the product.** `--tree-walk` is gone from `wzi run` and `wzi test`, and a
   command line that passes it is a usage error. The walker stays a test-only reference, in-process,
   and it goes once the independent Core references cover what it checks. It still refuses concurrent
   programs, now with `structured concurrency needs the bytecode VM`, since there is no flag to drop.
6. **Two roadmap rows.** G-108 decides how values are laid out in memory: aggregates in one block and
   flat lists of copyable values, which helps both engines and whose gain is unmeasured. G-109 is
   ahead-of-time native and depends on G-108. Both are M4 rows after the Foundation Baseline, neither is
   M1 or M2 work, and G-113's fixed point depends on G-109.
7. **What stands.** The door in item 3 of ADR-0176 stays: packaging and the outer library ring wait on
   the corpus differential and on the benchmark corpus running through general native lowering with
   matching checksums. That is about meaning and coverage, and today's lowering answers it through the
   library, so it does not move the tier into `wzi run`.
8. **ADR-0114 until G-109.** The image and `wizrun` keep their contract, and `wzi build --output` keeps
   emitting the image. A plain `wzi build` cannot mean both things, so G-109's record names how the
   image is requested once the executable takes the command. Nothing changes before then.

## Rejected

- **A tiered JIT in `wzi run`.** It would bring warm-up, less predictable timing and a JIT inside every
  run. It produces no standalone executable, so the self-hosting line would still need the
  ahead-of-time work, and it gives nothing on a target where a JIT is not allowed.
- **Switching today's tier on and fixing what the numbers show.** Each fix would be tiering work: lazy
  compilation, hotness counters, and generic bodies in a form that hops less. That builds the rejected
  design in pieces.
- **A hidden flag, a cargo feature or a second binary for the walker.** The CLI comparisons were checked
  one at a time, and each thing they proved is either covered in-process or is a property of the
  walker alone (see Tooling below). No real check needs a process-level route.
- **Deleting the walker now.** The Core references cover a bounded domain, and the in-process
  differential compares the whole corpus. The walker goes when that gap has closed.

## Interactions

- **Memory:** none. Every counter law and cost in
  [docs/design/memory.md](../design/memory.md#cost-model) stands. G-108 changes representation only and
  has to keep them.
- **Effects, authority, concurrency:** none in meaning. Launch authority is decided before an engine
  starts. Concurrency stays on the VM, and G-109 has to carry tasks into the executable.
- **Native and component boundaries:** ADR-0086's agreement between native and VM execution stands for
  every operation the lowering implements. Its exits to the VM, and ADR-0107's rules at that boundary,
  describe today's tier, and G-109's record states what replaces them as helpers take over. ADR-0107's
  pointwise proofs and ownership rules are about the lowering and carry over.
- **Tooling:** what each process-level walker comparison proved, and where that now lives:
  - `wzi run` and `wzi test` forwarding `--max-call-depth` to the walker:
    `call_depth_defaults.rs` and
    `treewalker_stack.rs` drive the walker with a profile
    in-process, and the CLI tests still pin forwarding on the VM.
  - Launch refusal and capability entries: authority is checked before the engine is chosen, and
    `capabilities.rs` runs both engines in-process.
  - Entry errors on stderr: `termination.rs` compares both.
  - Host-only observation reports: `runtime_observations.rs` under `crates/wizc/tests/` keeps the
    walker's categories. Writing such a report to a directory had no other caller and goes with the flag.
  - Site examples: each example's stdout is still compared with its stored expected file on the VM.
  - The LeetCode catalogue's `test` blocks and the comparison families' `wizzy-tree` route had no
    in-process twin at that scale. In-process, the walker now sees one recorded example per qualified
    program (`leetcode.rs`). The VM's answers stay checked by the
    test blocks' assertions and by the independent oracles on every case, so the VM loses no evidence.
    What goes is the walker's own exposure to those populations.

  `run_suite.py`'s records move to schema 3, without the `test_tw` step, the `divergence` field or the
  `backend-divergence` outcome. `qualify.py`'s routes become `wizzy`, `python`, `go` and `rust`. A
  retained schema-2 run and the current `qualification.json` keep their five routes as the record of
  what ran on their day.
- **Self-hosting:** `wzi build compiler.wzi` needs G-109, so G-113 depends on it.
  [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) already lets the code-generation
  substrate stay Rust.
- **Claims:** a speed statement says which engine it describes, and what `wzi run` executes is the VM.
  No bound is stated.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program's meaning changes. A
script that passes `--tree-walk` now fails with a usage error, and an observation report from the CLI
now always names the VM. The walker's refusal text no longer names the flag.

## Acceptance

`cargo test -p wzi --locked --test cli --test call_depth --test coverage --test launch --test runtime_observations`
and `cargo test -p wizc --locked --test leetcode --test law --test records --test claims --test thesis --test program --test links --test core_law --test vocabulary --test spec_fences`
pass; so do the harness unittest and the scripts unittest, `pnpm --dir site check`,
`pnpm --dir site examples:verify` with a release `wzi`, and
`node scripts/generate_agent_reference.mjs --check`. The ahead-of-time work has its own acceptance in
G-109, and none of it happens in this record's change.

## Rationale

Two engines give one answer to each question a programmer asks: the VM answers "run this now", with
fast startup, tasks and the full observation surface, and the executable answers "ship this". Other
languages draw the same line (`cited`):

- OCaml keeps a bytecode compiler beside `ocamlopt`, whose output is a standalone executable that does
  not need `ocamlrun`, at the price of longer compiles and larger files.
- Dart's `dart run` uses the VM's JIT, which suits development, and `dart compile exe` produces a
  standalone executable with a small runtime. Dart gives up something for this: its documentation says
  JIT code can reach a higher peak than AOT code with good training data, and the `exe` form has no
  `dart:mirrors`. Wizzy's VM takes the role of Dart's JIT without a compiler inside it.
- Mojo separates `mojo run`, which compiles a file and immediately executes it, from `mojo build`, which
  compiles it into an executable. `go run` also compiles and runs, which is the shape of the direction
  in item 4.
- Julia 1.9's native code caching took CSV's time to first execution from 11.66 s on Julia 1.7 to 0.08 s,
  which is what "fast and cached" has to mean before `wzi run` could use native code.
- A JIT added to an existing interpreter can pay little. PEP 836, since withdrawn with a resolution dated
  19 October 2026, describes CPython 3.15's JIT as roughly 4 to 12 percent faster by geometric mean on
  pyperformance, and as experimental and opt-in. The page does not state why it was withdrawn, and the
  record uses it only for that description.

The walker earned its place as the first executor
([ADR-0011](0011-interpreter-before-vm.md)) and as a differently built reference, and that reference is
a job for tests. As a flag it made every feature's cost "three backends" for users who gain nothing
from it, and it already refused concurrency.

Sources read for this record: the [OCaml manual on native-code compilation](https://ocaml.org/manual/5.3/native.html),
[Dart's overview](https://dart.dev/overview) and [`dart compile`](https://dart.dev/tools/dart-compile),
Mojo's [`run`](https://mojolang.org/docs/cli/run) and [`build`](https://mojolang.org/docs/cli/build),
[`go run`](https://pkg.go.dev/cmd/go#hdr-Compile_and_run_Go_program),
[PEP 836](https://peps.python.org/pep-0836/) and the
[Julia 1.9 highlights](https://julialang.org/blog/2023/04/julia-1.9-highlights/). Mojo's pages do not
say how `mojo run` compiles, and this record does not claim that it uses a JIT.

## Revisit if

A real program needs specialization only a running process can do, or an ahead-of-time build cannot
preserve a meaning the VM has. Either would reopen the rejected JIT, and that record would have to
answer the warm-up and standalone costs above with its own measurements on a named machine.

**Amended 2026-11-21 by [ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md).** The independent Core reference of decision 5 is `crates/wizcore`. The tree walker is deleted when that oracle covers the primitive relation, interfaces and full failure rendering, its third stage, because the walker shares the VM's value layer and the checker's cleanup tables and so checks nothing the VM could get wrong alone; it stays a test-only reference until then.

**Amended 2026-12-05 by [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md).** Three items change.

- Item 2's design is ADR-0230's: the monomorphized WIR-M program is lowered by Cranelift into an object, linked against a runtime archive that does not depend on the checker, and every instruction compiles or the build is refused.
- Item 3's "until the row replaces it" means: the hot-region tier, its VM fallbacks and native state on VM frames are deleted once every corpus and benchmark program builds to an executable.
- Item 8: ADR-0230 item 1 names how the portable image is requested once `wzi build` writes executables; `--output` keeps its meaning for both.

**Amended 2026-12-22 (decision 5).** The tree walker is deleted, because the condition the 2026-11-21 amendment set for it is met; [ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md) records how. "It stays a test-only reference until then" no longer holds. The VM, native code and the Core oracle are what a program's behaviour is compared on.

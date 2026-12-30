# Wizzy status

Wizzy runs, checks, tests, formats, packages and builds programs today, with one compiler
behind the command line, the editor and the tools. This page records what it does, capability by
capability, with the evidence for each. [ROADMAP.md](ROADMAP.md) owns the milestones and their
sequence; the accepted [decisions](docs/decisions/) and [specification](docs/spec/) govern both.

The evidence words, such as `tested` and `argued`, are defined in
[design/formal.md](docs/design/formal.md#evidence-classes).

| Fact | State | Evidence |
| --- | --- | --- |
| Milestones | M0 is held at `57a1d77` ([declaration](docs/declarations/m0.md)), M1 at `80cf76c` ([declaration](docs/declarations/m1.md)) and M2 at `6af4707` on the Linux reference host ([declaration](docs/declarations/m2.md)) | [ROADMAP.md](ROADMAP.md#program-map) |
| Version | The workspace is at `0.5.0` in [Cargo.toml](Cargo.toml). A crate version names the gate it corresponds to and is published when that gate is held ([tooling](docs/design/tooling.md#distribution)). The `v0.1`, `v0.2` and `v0.3` example corpora all run on this toolchain | [examples/](examples/) |
| Platforms | Source builds run on x86-64 Linux, Windows 11 (GNU), Windows Server 2025 (MSVC) and macOS 26 (Apple silicon). Release archives and standalone linking with `wzi build` target x86-64 Linux | [M2](docs/declarations/m2.md) for Linux, [M1](docs/declarations/m1.md) for Windows 11, [hosted tests at `14eb2cb06`](https://github.com/wizards-ecosystem/wizards-ink/actions/runs/52476079132) for Windows Server and macOS |
| Root capability | A permitted launch hands `fn main(caps: Caps)` an unforgeable root, and `std.fs`, `std.env`, `std.time`, `std.random`, `std.io`, `std.process`, `std.net` and `std.secrets` narrow it into capability values that their operations take. The same operations also have ambient forms, which a launch grant bounds; a dependency's public functions are refused undeclared ambient authority | [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md) |
| Packages | `wzi.toml`, minimal-version resolution, `wzi.lock`, a directory registry with signed provenance, the install diff with `allow`, `warn` and `deny` policy, and build plugins whose Wizzy code runs in a declared sandbox while the tools they start run with host authority; held with M2 on Linux | [chapter 14](docs/spec/14-packages.md) |
| WebAssembly and native | Programs instantiate Wasm components and call declared native C-ABI libraries through contract-checked bindings. `wzi build --emit wasm` writes a core Wasm module for the scalar subset. A restricted launch names each native binding it runs with `--allow native:<module>.<binding>`, because native code runs with the process's authority | [chapter 15](docs/spec/15-foreign-boundaries.md) |
| Compiler in Wizzy | The compiler in `compiler/` formats, checks and emits WIR-M for a subset of programs that includes its own source, and the bootstrap check compares two native generations of it. Rust verifies its output, generates native code and links | [bootstrap procedure](docs/design/compiler-architecture.md#reproducing-the-compiler) |
| Scheduling | Green tasks share one host thread, and the scheduler is reproducible under controlled inputs, which is a property of this scheduler and not a language guarantee ([ADR-0182](docs/decisions/0182-scope-deterministic-leaves-the-language.md)) | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) |
| Graph domains | Part of level `2026` ([ADR-0122](docs/decisions/0122-the-freeze-covers-what-compiles.md)). `Arena`, `Handle`, `Graph` and `Link` are prelude types written in Wizzy, with `a[h]`, `g[n]` and `g[l]` as checked index places and `for` over an arena, on the VM and the native tier. A domain shows its tag and slots, and persists through `snapshot`/`restore` and the plain records `std.json` encodes. The ordinary heap stays acyclic and needs no cycle collector | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md), [ADR-0206](docs/decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) |
| Proofs | T2 authority soundness, T8 capability safety and T9 manifest soundness (law 1), T3 and T4 value semantics and exclusivity (law 2), T10 and T11 transfer and cleanup (law 3), T7 scope and termination quiescence and T12 fault containment (law 4), T13 simulation adequacy (law 6) and T1 type soundness, on which laws 2 and 3 rest, are `argued` on paper for the actor-free fragment in [the argued cases](docs/formal/arguments.md), each with its premises and an adversarial matrix of corpus programs. Their actor clauses, T14 actor isolation, T5 data-race freedom (law 5) and T6 production preemption are `specified`. A nightly sweep runs every schedule of each concurrent law program on the oracle, counting owners at every step, for a program of at most 256 schedules of at most 100,000 steps, and names a larger one | [formal design](docs/design/formal.md) |

## Implemented and tested

| Area | What it does | Scope and evidence |
| --- | --- | --- |
| Core language | Runs, formats and checks the v0.1 and v0.2 surfaces and the six M1 forms: `if let` and `while let`, ordering chains, optional import aliases, two-phase `inout`, labeled payloads and struct updates | The syntax is closed for the Foundation Baseline under G-055: a new form takes a superseding owner decision and an accepted program |
| Numerics and bytes | `Int8` to `Uint128` with exact contextual literals, the bit operators, raw `Float32` and `Float64`, and `Bytes` with copy-on-write slices, endian access, checked UTF-8 and byte file I/O, on the VM and the native tier | Native code lowers 128-bit arithmetic, raw `%` and byte operations directly |
| Bytecode VM | The engine behind `wzi run`, `wzi test` and the REPL, with structured concurrency, cleanup and deterministic simulation | [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md) gives each engine its job |
| Native code | Cranelift lowers the whole program to machine code with no VM fallback, tasks included. `wzi build` links a standalone executable on x86-64 Linux and names the first failing body and instruction of a program the lowering refuses. Standalone programs load locked Wasm components, and the GNU Linux runtime loads locked native libraries | The corpus compares native code with the VM in process ([ADR-0230](docs/decisions/0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)) |
| WIR-M image | Compiling a program encodes it to one canonical image with no absolute path and decodes it through the WIR-M verifier, so every VM run in `wzi run`, `wzi test` and the corpus is an image run and the VM reads nothing from the checker | A sample of the corpus, and every program in the soak, compiles to one image twice and from a second checkout ([ADR-0214](docs/decisions/0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md)) |
| Interfaces | Explicit `interface` and `conform` declarations, coherent conditional conformance, UFCS requirements and authority ceilings; `try` converts a differing error through its one `ConvertsTo` conformance on the `Err` path | The eight acceptance programs run on the VM and as native code. G-046 is held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| Effects | Rank-1 inference across the call graph; `uses` checked both ways; stored and returned function types carry effect rows ordered by inclusion, and a value is held to the row it flows into | By-value and `read` parameter callbacks are capture-polymorphic; an `inout` function slot has a fixed row; `wzi fix` writes `uses` clauses |
| Authority | A compiler-computed report; whole-program `--allow` and `--deny-all` narrowing at launch for `run`, `test` and `repl`; scoped `--allow effect:target` grants; an `--audit` run report; and capability values for the filesystem, environment, clocks, randomness, the console, processes, the network and secrets | A restricted launch refuses a program that reaches a `trusted-native` or `opaque-native` binding unless `--allow native:<module>.<binding>` names it ([ADR-0208](docs/decisions/0208-two-corrections-close-the-claims-audit.md), [ADR-0212](docs/decisions/0212-a-restricted-launch-names-every-native-binding-it-runs.md)). Authority is enforced inside the process, and a child process runs with host authority; held with M2 at `6af4707` ([declaration](docs/declarations/m2.md)) |
| Resources | Structural linearity, one unwind and derived reverse-order cleanup on every exit. `fs.File`, `process.Child`, `process.Pipe`, `net.Listener` and `net.Socket` are the standard-library resource handles | `tested` on return, `try`, panic, cancellation, resource limit and `exit`. The VM drains a bounded number of deferred drops per turn, including teardown. Native code frees a whole value before the next task runs ([ADR-0140](docs/decisions/0140-teardown-retires-through-bounded-synthetic-turns.md), `implemented`) |
| Concurrency | Green tasks, scopes, channels, cancellation, `supervise` and deterministic simulation. `Transfer` is derived structurally: a resource moves between tasks with one owner and one close at every handoff. A scope closes its children's leftover results in its own task at exit, and a channel closes its queued resources where the binding or parameter holding its last handle is released ([ADR-0209](docs/decisions/0209-observable-cleanup-is-lexical.md)). No task handle outlives its scope | `argued` as T10 and T11 in [docs/formal/arguments.md](docs/formal/arguments.md) and `tested` by `crates/wizc/tests/programs/laws/`. Tasks share no mutable state, and a copy at a crossing is copy-on-write sharing |
| Collections | Insertion-ordered maps and sets over one tombstoned representation; deque drains, `insert_if_absent`, the `Iterator` interface and the aggregate helpers | The `for` loop takes the [iterable types in the spec](docs/spec/04-expressions-and-control-flow.md#loops-one-spelling-per-intent) |
| Serialization | Derived JSON over an ordinary `std.json`: one encoding per type, exact integers, byte arrays, labeled variants, external names and path-aware errors | A module that imports `std.json` gives its types an encoding; map values and reused generic values are `Copy` |
| Standard streams | `io.write`, `io.write_bytes`, `io.flush` and `io.read_bytes(n)` write and read standard output and input exactly, ambient and through `Console`, on every engine and in simulation | [ADR-0215](docs/decisions/0215-standard-output-and-input-are-exact-byte-streams.md) |
| Compiler queries | Typed holes, `expectedType`, `fits`, `allowedEffects`, `contextFor` with authority, ownership, cleanup and suspension facts, and `prefixTypability` with witnesses, through `wzi query`, `serve`, MCP and the LSP | The language-server subset, one MCP tool call, one hole's `expectedType` and its full and brief `fits` are `tested`. The [tool sessions](compiler/frontends.json) put the same questions to the Rust and the Wizzy compiler and fail when the replies differ |
| Incremental checking | The CLI and the shared service run on a compiler-owned query spine ([ADR-0143](docs/decisions/0143-the-compiler-owns-its-incremental-state.md)) that reuses constant, function, test, linearity, cleanup and effect results while their dependencies hold. Prepared editor updates publish all affected programs and buffers together, and a dropped candidate preserves the published revision | `implemented` and `tested`, with fresh-check comparisons ([spine record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md)); the [retention soak](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/RESULTS.md#soak-at-80cf76c) holds flat byte and owner floors at `80cf76c` across seven workloads |
| Compiler budgets | Every compiler request runs under work, storage, diagnostic and answer limits, and a refusal is a typed error such as `compiler-budget-exceeded` or `compiler-cancelled`. `check`, `fmt`, `fix`, `serve`, `lsp` and `mcp` take a validated `--compiler-limits` object, and the language server honors `$/cancelRequest` | [ADR-0177](docs/decisions/0177-three-kinds-of-compiler-limit.md) sorts the limits. The Linux memory qualification passes under a 1,073,741,824-byte `RLIMIT_AS` ceiling at `80cf76c`. G-024 and G-025 are held ([declaration](docs/declarations/m1.md)) |
| Guest budgets | Call depth is a declared per-task budget, 65,536 simultaneous calls by default, and every execution has one memory budget its tasks share, 2 GiB by default and at most, which `wzi run`, `wzi test` and `wzi repl` set with `--max-memory`. Reaching either is a typed resource limit | G-027 is held on Windows GNU and Linux ([declaration](docs/declarations/m0.md)); the memory limit is `tested` on the VM at zero and 32 KiB and at the default on both engines ([spec 07](docs/spec/07-errors.md#guest-memory-budget)) |
| Test coverage and faults | `wzi test --coverage` reports instruction and branch outcomes mapped to source spans, plus the compiler's failure catalogue and actual cleanup and host outcomes. `--fault-matrix` injects one failure at a time into a simulated run, replays every case and fails on incomplete cleanup | G-058 is held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| Tooling | Every command in the [CLI reference](site/src/content/docs/reference/cli.md). The Visual Studio Code extension in [editors/vscode](editors/vscode/README.md) highlights `.wzi` and starts `wzi lsp`; it is packaged from source as a `.vsix` | `wzi --help` at the same revision is the fact |
| Portable bytecode | A verified, budgeted scalar v1 contract and the detached `wizrun` runner, which executes an image with no compiler linked | [portable-bytecode design](docs/design/portable-bytecode.md) and the [Wizard's OS scalar handoff](docs/os-userland.md#scalar-compiler-handoff) |

## How the compiler is checked

- **Two engines and an oracle.** The corpus runs every program on the VM and as native code and
  compares them. The reference oracle in `crates/wizcore` runs Core's sequential, cleanup and
  concurrent rules, and the corpus requires the VM's output from every program inside its coverage
  and replays every distinct PCT schedule of the concurrent ones
  ([ADR-0224](docs/decisions/0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md)).
  The commit tier judges every program that claims a Core rule and a fixed third of the rest, and the
  nightly sweep judges at least 582 corpus `run` programs.
- **Generated programs.** [Differential and metamorphic samples](crates/wizc/tests/differential.rs)
  compare the engines on programs a seeded generator writes, and the WIR-M verifier runs on every compiled
  program.
- **Two compilers.** The [corpus runner](crates/wizc/tests/corpus/frontend.rs) checks `compiler/`
  with warnings denied and compares its syntax, formatting, declarations and typed bodies with
  stage 0. The [bootstrap check](docs/design/compiler-architecture.md#reproducing-the-compiler)
  compares builds from two directories.
- **Fuzzing and sanitizers.** The [fuzz matrix](fuzz/README.md), AddressSanitizer, Miri and the
  compiler-memory gate run overnight ([checks run in tiers](CONTRIBUTING.md#checks-run-in-tiers)).
- **130 algorithm problems.** The [comparison suite](evals/leetcode/README.md) solves each in Wizzy,
  Python, Go and Rust, and the corpus runs the Wizzy ones.

[CI](.github/workflows/ci.yml), [platforms](.github/workflows/platforms.yml),
[pull request checks](.github/workflows/pr.yml), [verify](.github/workflows/verify.yml) and the
[site build](.github/workflows/site.yml) run on GitHub's standard runners, and the
[run list](https://github.com/wizards-ecosystem/wizards-ink/actions) shows each run.

## Operating notes

Creating registry artifacts and package-cache entries requires filesystem support for atomic
exclusive directory rename. The Linux driver reports `cannot-write` when that operation is
unavailable. In WSL, keep package projects and registries on the Linux filesystem
([package guide](site/src/content/docs/guides/packages.md)).

How to run Wizzy well, and what to know when a program does one of these things.

### Authority

- **Isolate untrusted native code with the operating system.** Launch grants and capability values
  are enforced by the compiler and the runtime inside the process. A child process, a build tool and
  an allowed native library run with the process's or the host's full authority.
- **Treat write access to a registry directory as publishing authority.** A package's `owners.toml`
  and `versions.toml` are signed without a version or a snapshot and `yanked` is unsigned, so whoever
  can write the directory can serve an older signed owners file, hide newer versions or clear
  `yanked` ([ADR-0223](docs/decisions/0223-eight-corrections-close-the-security-audit.md)).
- **Run images this toolchain compiled.** A launch from an image is derived from the verified image's
  own code ([ADR-0237](docs/decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)).
  An image from another producer is confined by effect, and scoped grants confine this toolchain's
  output.

### Tasks, memory and supervision

- **Graph domains are part of level `2026`.** The migration promise covers them at the
  Foundation Baseline. The VM counts each
  [reclaimed slot](docs/design/memory.md) as the drain visits it. The `arena full` panic omits
  the place name required by [ADR-0206](docs/decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md)
  for G-096.
- **Which host calls park and which hold the thread.** A [host
  wait](docs/design/concurrency.md#host-waits), such as a timer or a socket read, parks only its own
  task. A file operation, a write to standard
  output, closing a child process, a call into a native library or a component and, on Windows, a read
  of standard input hold the thread until they return.
- **Deadlock is a runtime panic.** It fires when every task is blocked and no host operation is
  outstanding.
- **What `supervise` contains.** Panics, resource limits (call depth, the guest memory budget and
  component fuel) and component traps. A `close` that blocks holds the parent open, and memory outside
  the guest budget, such as a native library's, belongs to the process.
- **What the memory budget counts.** Guest values, handles, stacks, frames, spawned task records, inherited
  call traces and retained scope entries. The frames of implicit closes, values with no fields,
  fixed scope headers, native libraries, components and the compiler are outside it. An executable
  from `wzi build` carries the default. A `close` that keeps creating a resource in its own cleanup
  is stopped at a separate bound in each engine
  (`tested`).
- **At most 64 name lookups run at once in a process.** `net.connect` and `net.listen` resolve a host
  name on a thread of its own; a lookup past the limit fails at once with `net.Error`'s `Other`. A
  literal address needs no lookup.

### Native libraries and simulation

- **Library loading.** On Linux the loader maps a sealed copy of the verified bytes. On macOS and the
  BSDs it maps a private copy from the temporary directory, so that directory must allow execution and
  a library's `@loader_path` or `$ORIGIN` dependencies resolve beside the copy. Windows loads the
  verified path: spell the lock path exactly as the disk does, with no junction, symbolic link or short
  8.3 name inside the project. A refusal names the disk's spelling.
- **Static musl executables** use Wasm components; use the GNU Linux runtime for native libraries.
- **Simulation answers a native binding with its [Wizzy
  twin](docs/spec/15-foreign-boundaries.md#calling-a-binding).** A binding with no twin is an error.
  `wzi test --fault-matrix` runs the ordinary tests against the real library first, then simulates.
- **`wzi reduce`** targets the test's process group on Unix and its job object on Windows
  when the test exceeds its timeout.

### Program shapes

- **Build recursive generic code as you write it.** The image verifier and native lowering check the
  concrete instances of a generic function, including the callbacks, channels and tasks it carries.
- **Scope failures.** An owner receives the failure of the outermost failed scope whose children
  have all retired. The VM and native code follow the same delivery order.
- **WIR-M verification.** The verifier, for image format 12, derives every register's type from the
  image's type table, each body's entry and the declared frames and annotations, and checks each
  operand's representation. G-113 extends it to everything native code relies on
  ([ADR-0225](docs/decisions/0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)).

## Performance evidence

At `dcdb12819`, seven native memory workloads were compared with paired Go programs on
the laptop reference machine (Intel Core i7-10510U, Linux 6.12.121, Rust 1.97.1 and Go 1.27.5).
Seven fresh processes per workload measured at least 250 ms after a warmup. Native time ranged
from 0.201 times Go for shared copy-on-write to 15.988 times Go for task fanout. Go was faster
on six of seven workloads. The [full results](benchmarks/memory/RESULTS.md) include every row,
ranges, counters and the raw record's hash. `wzi run` executes on the VM.

The [December 29 and 30 benchmarks](benchmarks/README.md#measured-results) cover 19 linked native
programs, the VM and three projects of over a million lines each. On the Core i7-10510U,
stage 0 at `7102d0da1` opened the projects in 37.512 to 38.400 seconds. One-token edits
took 3.789 to 13.851 seconds. Each operation has one sample per shape
([scale results](benchmarks/scale/RESULTS.md#stage-0-editor-operations)).
The [M1 measurements](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md)
used smaller projects. [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md)
treats these values as reference points.

## Distribution

Stage the x86-64 Linux toolchain with `python3 scripts/toolchain.py <new-directory>`
([installation](site/src/content/docs/learn/installation.md)). That installs the Rust compiler. Install
from the checkout: the crates.io entries at `0.0.0` reserve the project's names.

The [release workflow](.github/workflows/release.yml) builds toolchain archives for x86-64 Linux, GNU and
musl, that hold the compiler written in Wizzy
([ADR-0244](docs/decisions/0244-the-first-preview-offers-x86-64-linux-only.md)), and refuses a compiler
that a retained bootstrap of the same commit did not reproduce. It publishes eleven crates: `wzi`,
`wizc`, `wizrt`, `wizrun`, `wizir`, `wizexec`, `wizcomp`, `wizgen`, `wizvm`, `wizwasm` and `wizhost`.
`wizbin` and `wizbin-component`, the static process entries a standalone executable links, ship inside
the archives. A release is promoted at [Gate 2](docs/launch/readiness.md#gate-2-public-preview).

## Keeping this page true

This is the one place that states current status; the roadmap states sequence and gates. The site stages
this page, and [README.md](README.md) links it. Any change that marks a milestone or gate held updates
this page, the matching [claims-matrix](docs/launch/claims.md) rows and the readiness boxes in the same
change. A fresh agent that did not write the change reviews the claims at every candidate SHA, reading
the documentation at that SHA
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
Some accepted decisions are kept by review at each milestone, and
[ADR-0213](docs/decisions/0213-ten-corrections-close-the-m3-records-audit.md) lists them. Studies and raw
records live outside the tree at the
[evidence tag](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11)
([ADR-0174](docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)),
and accepted ADRs and the spec override all of it.

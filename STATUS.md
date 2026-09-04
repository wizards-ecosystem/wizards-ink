# Wizzy status

What is true of this tree today. [ROADMAP.md](ROADMAP.md) says what is planned and in what
order; this page says what is built, what is only specified, and what is known to be
missing or wrong. Accepted decisions in [docs/decisions/](docs/decisions/) and the
normative [spec](docs/spec/) remain law over both.

Wizzy is **experimental, pre-0.1, source-only, and not for production use.** The workspace
version is `0.0.1`, the repository is private, and there are no released artifacts,
installable crates, or published site. A crate version, when one is spent, will name the
completed roadmap gate it corresponds to rather than a maturity claim
([tooling](docs/design/tooling.md)).

## Implemented and tested

| Area | What holds | Where it stops |
| --- | --- | --- |
| Core language | The v0.1 and v0.2 surfaces run, format, and check | An experimental implementation, not a stability promise |
| Tree walker | The reference interpreter | Shared non-concurrent subset only; it refuses concurrency explicitly |
| Bytecode VM | The default runner for `run` and `test` | Where structured concurrency lives |
| Effects | Rank-1 inference across the call graph; `uses` checked both ways | Effect rows in stored function types are v0.3 |
| Authority | Compiler-computed report; whole-program `--allow` and `--deny-all` narrowing at launch, for `run`, `test` and `repl`; the root `Caps` it authorizes handed to `fn main(caps: Caps)` | Attenuation, scoped grants, capability-taking primitives, and package approval are v0.3 |
| Resources | Structural linearity, one unwind, derived reverse-order cleanup | No standard-library resource handles; some data positions stay forbidden |
| Concurrency | Green tasks, scopes, channels, cancellation, deterministic simulation | One host thread; no shared mutable state; VM only |
| Collections | Insertion-ordered maps and sets over one tombstoned representation | Maps never reach the native tier by design |
| Tooling | `check` `run` `build` `test` `new` `fix` `fmt` `effects` `capabilities` `doc` `explain` `explain-memory` `merge` `repl` `serve` `lsp` `mcp` | No released editor integration |
| Portable bytecode | A verified, budgeted scalar contract and a detached runner | A closed subset, not the whole language |

Every accepted example is compiler-tested on Linux, macOS, and Windows, and Ubuntu
additionally checks each one through the public CLI rather than the library. A nightly soak
runs the generated differential suite and the both-backend rehearsal.

## Implemented but experimental or incomplete

- **Native tier.** Cranelift lowering executes hot regions and is covered by
  VM/native differential tests, but there is no user-facing native-output command.
- **Query spine routing.** The CLI and the shared service both run on the persistent query
  spine. Finer-grained checker invalidation is v0.3 tooling work.
- **Compiler-question catalogue.** The service and MCP share one catalogue; LSP maps the
  editor operations it supports. One answer differs in precision: catalogued `members`
  returns a list, so a position that is no member access and one whose receiver admits
  nothing both answer empty, while LSP keeps that distinction.

## Specified but not implemented

Capability values and attenuation, package resolution and install-time approval, OS
sandboxing, effect rows in stored function types, actors and `Shared<T>`, tagged strings,
`Json` as a derived trait, and the standard library's outer ring are all v0.3 or later. The
theory track's T1 through T7 are `specified`; none is `argued` or `mechanized`.

**WebAssembly is not implemented.** CI compiles `wizc` for `wasm32-unknown-unknown` with
warnings denied, which keeps target-specific dead code from accumulating. A compile target
is not a backend: nothing emits or executes Wasm.

**Self-hosting does not exist.** `generated/selfhost/` is a compiler-shaped rehearsal
written in Wizzy that runs on both backends. It is preparation, not a compiler that builds
the compiler, and the v0.4 entry gate is not held. That gate asks for the memory model and
syntax to be closed and stable through one full version. The memory half is closed now
that the deferred-drop path conforms; the syntax half is not, because syntax moved during
v0.2 and the interval has to run through a whole version from the last accepted change
([readiness audit](docs/research/self-hosting-readiness-2026-09-01.md)).

## Known defects and limitations

- No known P0 correctness defect, and no known interpreter/VM semantic divergence.
- **VM teardown drains without a budget.** During execution every deferred-drop drain
  keeps ADR-0018's per-turn budget, including at task retirement. Teardown drains what is
  left in one step, because no turn remains to charge it to. `unbudgeted_drained` in
  `wizc::memory::runtime_counters` counts exactly that, and it is the only path that
  reaches it.
- Deadlock is a runtime error. The language offers no static liveness guarantee.
- Scheduling is single-threaded and schedule-deterministic. That is a property of this
  scheduler, not a language guarantee, and it is weaker than the schedule independence a
  `deterministic` scope buys.
- Reproducible builds are a v0.4 gate, not a current property. Runtime behavior varies
  through declared host effects and through concurrency.
- Everything under [docs/research/](docs/research/) is evidence, not law: dated passes and
  ledgers kept so a conclusion can be traced to what justified it. Accepted ADRs and the
  spec override all of it.

## Performance evidence

The retained record is
[benchmarks/memory/gate-2026-09-02.json](benchmarks/memory/gate-2026-09-02.json), measured
2026-09-02: five samples over seven workloads, all within the project's 1.5× Go gate at
0.226× to 1.284×, with matching checksums, balanced counters, and mechanically verified
native hot paths. It is bound to a clean commit and tree, on one Windows machine with one
CPU and one toolchain pairing. It is not a general claim that Wizzy is faster than Go, and
it says nothing about variance across machines. Full method and every retained run are in
[benchmarks/memory/RESULTS.md](benchmarks/memory/RESULTS.md).

## Release readiness

Nothing is published: no tag, no release, no crates.io reservation, no deployed site, no
released editor integration. Publication waits on the v0.3 end-to-end package and
attenuated-authority gate and on every hard blocker in
[docs/launch/readiness.md](docs/launch/readiness.md) passing at one immutable candidate
SHA. The claim-by-claim position for public copy is
[docs/launch/claims.md](docs/launch/claims.md).

## Keeping this page true

This is the one place that states current status; the roadmap states sequence and gates.
Any change that marks a roadmap phase held updates this page, the matching claims-matrix
rows, and the launch-readiness boxes in the same change. Tests pin evidence links and
forbidden status wording, but a human claim review is still required at every candidate
SHA.

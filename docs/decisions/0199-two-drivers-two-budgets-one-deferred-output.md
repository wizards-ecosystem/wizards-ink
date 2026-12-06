# ADR-0199: Two drivers, two budgets, one deferred output

- Status: accepted
- Date: 2026-11-09
- Extends: [ADR-0128](0128-there-are-two-foreign-boundaries.md) (the platform seam it assigned to G-082),
  [ADR-0083](0083-one-runtime-driver.md) (one driver, two modes, and a driver that every new host
  capability must extend), [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (the
  shipped runtime stays small)
- Amended by: [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) (`RuntimeDriver` moves to `wizexec`, and the host-tooling budget is enforced per runtime crate)

## Problem

G-082 asks for a platform seam for Wizard's OS, and the row packs four separate things into one
acceptance: two dependency budgets, a driver contract, a named request set, and "one core module runs on
the OS driver with the same output as the VM". Some of those can hold in M2 and one cannot.

**C15, "decided in the record that lands that seam" does not say "built".** ADR-0128 (lines 119-125) says
that delivering a Wizzy program as a core `wasip1` module "is a backend output format, not a foreign
boundary; it belongs to the platform seam G-082 names, is decided in the record that lands that seam".
The G-082 row in ROADMAP.md says the OS "receives a core Wasm module as a backend output format whose
imports map onto that driver" and ends its acceptance with a module that runs on the OS driver. A reader
cannot tell whether the record must contain the output, or the implementation, or both. Neither can
hold at M2: [ROADMAP.md](../../ROADMAP.md) says nothing emits or executes Wasm, `wzi build` emits the
portable image until G-109
([ADR-0180](0180-two-engines-with-separate-jobs.md) items 2 and 8), and the OS belongs to a separate
repository whose revision the Wizzy side must bind before it claims compatibility
([os-userland.md](../os-userland.md), "Cross-repository evidence").

**The budgets collide once wasmtime lands.** Two crates stand on each side today: `wizc` carries
`cap-std`, `libc`, `rustix`, `windows-sys` and Cranelift, and `wizrt` is `#![no_std]`, `#![forbid(unsafe_code)]`
with an empty `[dependencies]`. [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)
adds a very large dependency to the first. Nothing but habit keeps it out of the second, and
[scripts/os_handoff_gate.py](../../scripts/os_handoff_gate.py) checks the scalar handoff, not the budgets.

**The seam has one trait and the OS needs six families.** `wizrt::Platform`
([execute.rs](../../crates/wizrt/src/execute.rs) line 69) has `stdout` and `stderr`. The row's acceptance
names "handles, ring I/O, monotonic time, console, spawn, and the bootstrap channel", and
[os-userland.md](../os-userland.md) requires that the target driver "must not invent ambient environment
or filesystem-root APIs".

## Program

[crates/wizrt-target-witness](../../crates/wizrt-target-witness) is the accepted program: an adapter that
runs the compiler fixture `compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi` on the
detached runtime and produces the VM's output, which `scripts/os_handoff_gate.py` proves under
`x86_64-unknown-none`. It is the scalar form of the seam this record widens, and it is where the new
driver's first implementation is checked.

## Decision

**There are two drivers with two dependency budgets, and the core Wasm module is decided here and
delivered later.** `RuntimeDriver` in `wizc` is the host-tooling driver, with the host-tooling budget:
`cap-std`, `libc`, `rustix`, `windows-sys` and wasmtime, plus the compiler's own existing dependencies.
`TargetDriver` is the shipped-runtime driver, a trait in `wizrt` (the trait `Platform` becomes, without
a second name) with the shipped-runtime budget: no dependencies, `#![no_std]` plus `alloc`, and
`#![forbid(unsafe_code)]`. The OS adapter is an implementation of `TargetDriver` bound to one Bedrock
revision by the OS owner; the Wizzy side makes no claim about an OS revision it has not bound. The
request set `TargetDriver` names is closed: handles, ring I/O (submit, complete, cancel or abandon),
monotonic time, console, spawn, and the bootstrap channel. It has no environment-variable request, no
filesystem-root request and no wall-clock request, so nothing ambient can be invented
(`now` and `monotonic` stay two requests on the host driver and only `monotonic` is on this one). Every
request is also a `[P-DRIVER]` rule and a Core index row, as ADR-0083 requires of any host capability.
The core Wasm module is a `wzi build` output format. Its format is decided here: a core WebAssembly
module, not a component; one linear memory; imports that are exactly the `TargetDriver` requests and
nothing else, so no WASI; and entry and import names fixed by the Bedrock revision the OS owner binds,
not by this record. It is not a foreign boundary: the Component Model stays the only foreign trust
boundary ([ADR-0128](0128-there-are-two-foreign-boundaries.md)), and whether a Wizzy program is also
emitted as a component is not decided here
([ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)). Delivery of the
format is deferred, with this dated note: on 2026-11-09 the module is not built, because `wzi build` has
no code generator for it until G-109 and because no Bedrock revision is bound. G-082's acceptance
splits accordingly. What holds in M2 is the record, the two budgets enforced by
`scripts/os_handoff_gate.py` (which fails when a host-tooling dependency, wasmtime among them, reaches the
shipped-runtime crates' dependency closure), and the named request set as `TargetDriver`'s items. The
clause "one core module runs on the OS driver with the same output as the VM" waits for a Bedrock revision
the OS owner binds and for the backend that emits the module. The owner edits the ROADMAP row to match;
this record edits no row.

> **Tooling note, 2026-11-23.** This record describes `scripts/os_handoff_gate.py` wrongly in two
> places. The script does not run the witness and proves nothing about its output: it reads
> `cargo metadata` and fails when `wizc` or `wzi` gains a non-dev dependency outside its
> host-tooling budget, when `wizrt`, `wizrun` or `wizrt-target-witness` depend on anything but
> their named siblings, or when one of those three has a build script. The witness's agreement
> with the VM is held by `crates/wizrt-target-witness/tests/fixture.rs`, and its build for
> `x86_64-unknown-none` by the `portable-runtime` job of `scripts/check.py`. The budgets and
> what this record decides are unchanged.

## Rejected

- **One driver trait for the host and the target.** The host driver carries `fs`, `env`, args and
  scheduling choices the target must not have, and the target's `no_std` budget cannot reach a trait that
  names `std::io`. A single trait would force the weaker side's constraints on the stronger, or the
  reverse, and the OS would receive ambient APIs it was told never to get.
- **Waiting for the OS to land the seam.** The OS repository is out of scope here, and G-111 lists G-082
  among its dependencies, so the whole Foundation Baseline would wait on another project's schedule.
  Deciding the seam and its output now is what lets the OS bind a revision against a fixed contract.
- **Building the core module in M2.** It would be a code generator written before G-109's monomorphized
  executable it should share a front end with, and it could not be checked against an OS driver that
  does not exist; a module that passes only against a witness the Wizzy repository wrote is a claim the
  OS owner cannot rely on.
- **A feature flag that keeps wasmtime out of default builds so one budget serves both.** It makes the
  budget depend on who built the tree, and a `cargo` feature is not an audit. The gate reads the
  dependency graph.
- **Recording the output format only in the OS repository.** The Wizzy side needs the import set to be the
  driver and nothing else, so the constraint belongs here, where the compiler is.

## Interactions

- **Memory.** None. The core module's linear memory is a backend concern for the record that builds it.
- **Effects.** None. A driver request is not an effect; effects are checked before any driver runs.
- **Authority.** The target driver receives no ambient environment or filesystem root, which is the
  capability design's premise (ADR-0184): authority is minted from the root the loader hands in, not from
  a request the runtime may call on its own.
- **Concurrency.** Ring I/O completes through the host-wait completions of ADR-0185: the driver reports a
  completion once per scheduler turn, and cancel or abandon is the same rule on both drivers.
- **Tooling.** `scripts/os_handoff_gate.py` and its test gain the budget audit; `wzi build` keeps emitting
  the portable image until the output is delivered, and the tooling page's `--wasm` sentence says so.
- **Native and component boundaries.** The core module is neither. wasmtime and the component runtime
  live in the host-tooling budget and never in `wizrt`.
- **Self-hosting.** The shipped runtime stays small enough to remain the substrate beneath the self-hosted
  compiler ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)); `no_std` plus `alloc`
  is a path this record keeps open and the OS binds later.

## Migration status

Pre-baseline, landing at M2 under [ADR-0126](0126-stability-is-earned-in-stages.md). Renaming `Platform`
to `TargetDriver` touches `wizrt`, `wizrt-target-witness` and `wizrun`, all unreleased, and changes no
program's meaning; no migration epoch is needed
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). A pinned project experiences nothing.

## Acceptance

- [`scripts/test_os_handoff_gate.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_os_handoff_gate.py) (task C6): the budget audit fails on a host-tooling dependency in the
  shipped-runtime crates' closure, and passes on today's graph.
- `crates/wizrt` tests: `TargetDriver` names exactly the request families above and no environment,
  filesystem-root or wall-clock request, and the witness adapter implements it.
- [`crates/wizc/tests/core_law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/core_law.rs): each request has a `[P-DRIVER]` rule and an index row.
- Research gate, deferred: the core Wasm module runs on an OS driver with the VM's output, at the milestone
  where the OS owner binds a Bedrock revision and G-109 provides the emitting backend.

## Rationale

Splitting a runtime into the part that compiles and tests programs and the part a target ships is
ordinary: the detached runtime already exists in this tree as `wizrt`, and the gate that proves the scalar
handoff already runs against it. The budgets are the same idea applied to dependencies, and the audit
makes it a fact the tree checks (`tested` once the gate runs). The record separates deciding a format from
building it because the first costs one decision and the second needs two inputs the Wizzy repository
does not own. ADR-0128 already said the platform seam names this output and does not require the OS to
adopt the Component Model; this record keeps both halves, and says plainly what is not built.

## Revisit if

The OS owner binds a Bedrock revision with a request the six families lack or a different import shape;
G-109 lands a backend cheap enough to emit the module in the same pass; or the host-tooling and
shipped-runtime budgets prove to need a shared crate, which would mean the line between them is drawn in
the wrong place.

**Amended 2026-12-05 by [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md).** `RuntimeDriver` is the host driver of the runtime crate `wizexec`, not of `wizc`, so an executable runs on it without the compiler. The host-tooling budget is no longer one set for `wizc`: `scripts/os_handoff_gate.py` names one budget per crate of ADR-0230 item 6, each a subset of this record's host-tooling budget, and wasmtime reaches only the component runtime and the second executable archive, which the build chooses from a program's declarations rather than a cargo feature. An executable is a host program on `RuntimeDriver`. The shipped-runtime budget, `TargetDriver` and the core Wasm module are unchanged, and the module's runtime is decided with G-138.

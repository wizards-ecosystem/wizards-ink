# ADR-0196: A component is instantiated with Wizzy callables and nothing else

- Status: accepted
- Date: 2026-11-09
- Extends: [ADR-0128](0128-there-are-two-foreign-boundaries.md) (the component boundary gets its runtime),
  [ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) (FD-12 gets its payload),
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) (a component resource is task-bound)
- Amends: [ADR-0026](0026-interop-components.md) ("The manifest stays proved": a component's authority is
  reported `component-enforced`), [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md)
  lines 114-116 (components receive canonical values and linear handles, not "copied resources")
- Amended by: the owner's 2026-11-10 decisions (see the amendment note below),
  [ADR-0202](0202-four-records-follow-the-m2-audit.md),
  [ADR-0223](0223-eight-corrections-close-the-security-audit.md) (a component call is metered by fuel and interruptible),
  [ADR-0229](0229-generated-wrappers-are-trees-with-names-no-program-can-write.md) (the wrappers are tree nodes with names no program can write)

## Problem

ADR-0128 made the Wasm component the isolated boundary and left it with no runtime, no way for the
program to say what the component may call, and two statements elsewhere that still disagree with it.

**C13, the manifest cannot be both proved and enforced.** ADR-0026 (lines 49-51) says "**The manifest
stays proved.** A component's effects are the imports it was instantiated with ... `wzi capabilities` has
no asserted category, because nothing asserts." ADR-0128 then names the class `component-enforced`:
authority "is what the instantiation handed over, enforced by the boundary". Those are different claims.
The compiler proves what the handed callables can do, because they are Wizzy. It does not prove what the
guest's instructions cannot do; the boundary does, by giving the guest nothing else to call.

**C14, a resource cannot be copied.** ADR-0134 lines 114-116 say components "receive canonical values or
copied resources". ADR-0026 (lines 58-59) and ADR-0128 say a foreign handle crosses as an opaque,
linear resource. A linear value has no copy (ADR-0082).

**The imports have no source form.** ADR-0026's sketch writes `import fs.read as read`, a name from a
capability design that [ADR-0128](0128-there-are-two-foreign-boundaries.md) and the M2 capability work
replace with values (ADR-0184). A component that is handed "a capability" has to be handed something a
program can write down, and the simulation has to be able to replace it.

**The runtime is unchosen.** [ROADMAP.md](../../ROADMAP.md) says today "nothing emits or executes Wasm".
Embedding a runtime adds a large dependency to the host-tooling budget, which
[ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md) closes to a short list
of licenses, and WASI 0.3.0 (2026-06-11) moved asynchronous calls into the canonical ABI.

## Program

[examples/v0.3/http_service.wzi](../../examples/v0.3/http_service.wzi) is the accepted program, and
G-078's acceptance is its plugin: an untrusted formatter, denied the filesystem and the network. The
declaration and its use, in the spellings this record decides:

```wzi no-parse
component formatter from "formatter.wasm" {
    world "wizzy:plugin/formatter"
    import log(line: String) uses io
    resource Session {
        fn feed(s: read Session, text: String) -> Result<String, String>
    }
    fn open(width: Int32) -> Session
}

fn tidy(body: String) -> Result<String, String> uses io {
    let plugin = formatter.instantiate(log = fn(line: String) { print(line) })
    let session = plugin.open(80)
    session.feed(body)
}
```

`plugin` and `session` are linear and close at the end of `tidy`, newest first. The component can call
`log` and nothing else: a formatter that also imports `wasi:filesystem/types` is refused at
instantiation, naming that import.

## Decision

**A component is a Wasm component run by wasmtime 48 without WASI, and it is instantiated with Wizzy
callables and nothing else.** The declaration is `component <name> from "<artifact>" { world
"<pkg:iface/world>" ... }`; `component` is already a claimed word. Its body names the `world`, each
`import f(params) uses <row>`, each `resource R { fn ... }` and each exported `fn`. `name.instantiate(f =
callable, ...)` takes one callable per declared import and returns a linear `Instance` whose `close`
drops the store. Because the callables are ordinary closures that capture capability values, a
simulation replaces them by construction. Exports are functions of the component's module whose first
parameter is the `Instance`, so `plugin.open(80)` reads by the language's first-parameter overloading.
Each import runs a Wizzy callable through `[R-DIRTY]` as a `Linker::func_new` closure, so the rules of
[ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) hold:
no suspension, no cancellation delivery inside, guest-call admission as ordinary. An import the
declaration does not list, which includes every `wasi:*` import, is `error[component-import-denied]`
naming it, raised before any guest code runs; an artifact whose world differs from the declaration is
`error[component-world-mismatch]`; the artifact's sha256 is verified against the lock before it is
compiled. Values cross by the canonical ABI through wasmtime's dynamic `Val` API, which is chosen over
generated bindings because the WIT is known to the Wizzy compiler: `String`, `List<T>`, `Option<T>`,
`Result<T, E>`, `Bytes` (`list<u8>`) and numerics by width. A WIT `own` is a linear Wizzy value, closed
exactly once; a WIT `borrow` is a `read` parameter, task-bound by default
([ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md)). A trap is
`FailureCause::ComponentTrap(ComponentFault { component, instance, code, message })`, host kind
`component-trap`: the instance is poisoned, its store dropped and its resources closed at the boundary
(FD-12), and it travels the one unwind carrier the way `ResourceLimit` does. A Wizzy panic or resource
limit inside an import traps the instance, and the wrapper re-raises the original carrier, not a
`ComponentTrap`. Only synchronous canonical ABI is admitted: an async canonical option is
`error[unsupported-boundary]` with the reason `async-canonical-abi`, and so is an import kind outside the
declared set (`import-kind`). A component call is dirty and is not a cancellation point; it is
bounded only by the component, and M2 sets no fuel or epoch budget. The dependency is wasmtime 48 with
the features `component-model`, `cranelift` and `runtime`, license Apache-2.0 WITH LLVM-exception,
which `deny.toml` already allows, gated on `cfg(not(target_family = "wasm"))`, with the dev-profile
opt-level override `cranelift-codegen` has. It is unconditional on those targets. Fixtures are text:
WAT and WIT assembled at test time by `wit-component` and `wat` dev-dependencies, so no binary is in
the tree. Emitting a Wizzy program as a component is not decided here.

## Rejected

- **A cargo feature for wasmtime.** A feature nobody builds without is inert configuration, and a build
  that lacks it would refuse every `component` item at run time instead of at the dependency list. The
  clean-build delta is recorded once instead.
- **A separate process for the component runtime.** It would put a second protocol, a second set of
  failure modes and an unattributed crash path between the program and the guest, to avoid a dependency
  `Cargo.lock` already half carries (`wasmtime-internal-core`, at the same Cranelift generation as
  `cranelift-codegen`).
- **`bindgen!`-generated bindings.** They generate Rust for a WIT fixed when the toolchain is built; the
  Wizzy compiler learns the WIT when it reads the program, so the typed path cannot exist and the
  dynamic `Val` API is the only one that does.
- **Granting WASI by default, or a WASI allow-list.** A WASI world gives the guest ambient authority the
  program never wrote down, and an allow-list is a second authority vocabulary beside `uses`. A guest
  that wants a clock or a file is handed a callable that does it.
- **Async canonical options in M2.** WASI 0.3.0 changed the canonical ABI to carry them, and no M2
  program needs a streaming plugin. They are refused with a reason, not half supported.

## Interactions

- **Memory.** A component's linear memory and store are its own; nothing of it is a Wizzy pointer.
  Values copy across by the canonical ABI, and an `own` resource is a linear handle, so there is no
  "copied resource" ([ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md), amended). A `borrow`
  lasts for the call.
- **Effects.** An import's `uses` row is a ceiling the handed callable must fit, and the effects of the
  callables a caller hands over enter its inferred row by the ordinary rule.
- **Authority.** The guest holds exactly the callables handed to it. The class is `component-enforced`,
  not `proved`
  ([ADR-0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md)): the compiler proves the handed
  callables, the boundary enforces the guest. Information flow is conservative at the boundary
  ([ADR-0084](0084-information-flow-is-not-authority.md)). A callable is delegated across tasks
  explicitly, as every copyable capability is.
- **Concurrency.** A trap is a child fault at the boundary and is supervisable
  ([ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md)). `Instance` and `Session`
  are task-bound unless a later record gives them `Transfer`. A looping guest holds its task.
- **Tooling.** `wzi capabilities` shows `component-enforced (component formatter, sha256:...)`;
  `wzi doc` prints the class beside each export; the denial message names the offending import.
- **Native and component boundaries.** This record is the component one; both boundaries share
  `[R-DIRTY]` and a parity table test exercises the same operations on each. The core Wasm module a
  host receives as a build output is not a foreign boundary
  ([ADR-0199](0199-two-drivers-two-budgets-one-deferred-output.md)).
- **Self-hosting.** The self-hosted compiler needs no component; the embedded runtime stays in the
  host-tooling dependency budget and not in the shipped runtime.

## Migration status

Pre-baseline, landing at M2 under [ADR-0126](0126-stability-is-earned-in-stages.md). `component` is
reserved and no program compiles with it, so giving it meaning reinterprets nothing
([ADR-0122](0122-the-freeze-covers-what-compiles.md), [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).
A pinned project experiences nothing until it declares a component; once it does, wasmtime is part of
the toolchain it builds with.

## Acceptance

- `crates/wizc/tests/component.rs` with `fixtures/component/*.{wat,wit}` (task C4): a plugin importing
  `wasi:filesystem` and one importing `wasi:sockets` are each refused by name; a `Session` round-trips
  (`own` out, `borrow` in, `own` back, closed once); an `unreachable` trap is contained and the next
  instance works; a parity table runs the same operations through the native and component
  boundaries. Abnormal exits: a trap, a panic inside an import, cancellation requested during a call and
  delivered after, a resource limit inside an import, a world mismatch, a digest mismatch, and an async
  option refused.
- Fuzz target `component_imports` (the ninth): arbitrary import sets and worlds either instantiate with
  exactly the declared imports or are refused with a closed reason.
- `cargo deny check licenses` passes with `deny.toml` unchanged.
- Miri scope: no new `unsafe` file; wasmtime is a dependency, not reviewed code, and the Wizzy side of
  the boundary is safe Rust.

## Rationale

The component model's canonical ABI is the one Wasm surface whose imports are typed well enough for
`component-enforced` to mean something, which is why ADR-0128 chose it, and the guarantee is
capability-style: a guest has only what it is given. Handing it Wizzy closures is the smallest way to
say that. The closure carries the capability, the simulation replaces it, and the `uses` row on the
import is the same ceiling every stored callable already carries (IX-04). The Rust project treats
`wasm32-wasip3` as a tier-2 goal and wasmtime has implemented the final WASI 0.3.0 since release 46
(`cited`); this record takes that release line, drops WASI, and so does not depend on the 0.3.0 surface
it declines to use. Wasmtime's `Linker`, `Resource<T>`, `ResourceTable` and `ResourceAny` supply the
dynamic resource machinery, and the canonical ABI refuses to remove a lent `own`, which gives the
`read`-parameter reading of `borrow` its enforcement for free.

The cost is the one ADR-0026 named: a Wasm runtime in the toolchain. The mitigation is measured, not
asserted: the same Cranelift generation is already built, and the clean-build delta is recorded once
under [ADR-0176](0176-performance-numbers-are-information-not-doors.md) as information, not a gate.

## Revisit if

A program needs a streaming or asynchronous plugin, which reopens the async options; a hostile guest
that loops makes the missing fuel or epoch budget a defect and not a limit; wasmtime's compile-time
cost blocks the merge tier; or Wizzy-as-component is taken up with the Wasm backend of G-109 and
G-082, which would amend this record's last sentence.

**Amended 2026-11-10.** `instantiate` labels its imports with a colon (`log: fn(...)`), as every Wizzy label does. The generated instance type is `<Component>Instance`. A compiled component carries no world name, so the `world` string is checked through the artifact's imports, exports, signatures and exported-interface package prefix. No licence allow-list gates wasmtime's dependencies (ADR-0141's 2026-11-10 note).

**Amended 2026-11-21.** Every component call starts with 2^30 units of wasmtime fuel and ends as a `component-fuel` resource limit when it burns them, and a pending host signal ends a running call through epoch interruption; "M2 sets no fuel or epoch budget" and "a looping guest holds its task" no longer hold ([ADR-0223](0223-eight-corrections-close-the-security-audit.md)).

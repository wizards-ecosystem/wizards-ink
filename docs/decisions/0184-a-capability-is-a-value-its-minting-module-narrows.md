# ADR-0184: A capability is a value its minting module narrows

- Status: accepted
- Date: 2026-11-09
- Amends: [ADR-0009](0009-layered-authority.md) (the attenuation spellings),
  [ADR-0028](0028-stdlib-scope.md) (the file resource is `fs.File`),
  [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md) (where a bound is stored, and
  that a test block may receive a root), and
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) (names the delegation primitive)
- Extends: [ADR-0037](0037-surface-forks.md) (first-parameter overloading carries every attenuator),
  [ADR-0081](0081-opaque-types-seal-construction.md) (capability types are ordinary `pub opaque` types)
- Amended by: the owner's 2026-11-10 decisions (see the amendment note below),
  [ADR-0203](0203-eight-corrections-close-the-m2-audit.md),
  [ADR-0211](0211-a-function-type-with-no-uses-holds-no-capability.md)

## Problem

Layer 2 of the authority model has no spelling the language can accept. The decided sketch is
`caps.fs.read_only(p)` and `caps.with(net: caps.net.host(H))`
([design/authority.md](../design/authority.md) lines 67-68 and 138-140, restating ADR-0123's
equivalence for `--allow net:H`). But `Caps` is a sealed opaque: [spec/09](../spec/09-modules.md)
lines 140-150 say an opaque has no field access outside its module, and lines 158-160 say the
capability runtime reuses that mechanism rather than receiving "a privileged representation".
`caps.fs` is a field read, and a privileged accessor is that privileged representation. Line 249-250
of the same chapter states the gap: attenuating a `Caps` and capability-taking library operations "are
later v0.3 work and do not exist".

Four more places disagree with each other or with the rest of the language:

- ADR-0028 (line 73) and [spec/12](../spec/12-resources.md) line 263 call the file resource
  `FileHandle`. ADR-0028 used the name to explain why first-parameter overloading is required, and the
  owner's G-081 row says `File`.
- [spec/11](../spec/11-concurrency.md) line 207 says a channel payload cannot be or contain a
  capability, and ADR-0132 says a copyable capability "is delegated explicitly according to its
  capability contract". No record names that delegation, so a task cannot receive a directory.
- [spec/09](../spec/09-modules.md) line 255 says a test block takes no arguments and no expression
  makes a `Caps`, which ADR-0123's third Revisit bullet names as the trigger for a test root. A test of
  an attenuating program has no authority to narrow.
- ADR-0123 says the root stands for what was checked, and
  [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) says a capability-native
  host materializes it from the handles the loader passed. They describe one value from two sides, and
  neither says a loader that passed fewer handles than the need refuses the launch.

## Program

[`examples/v0.3/root_capability.wzi`](../../examples/v0.3/root_capability.wzi) is the accepted program
for the root. The programs this record admits are written out with the decided spellings. The first
becomes `examples/v0.3/session_token.wzi`, and its `test` block carries the one new syntax:

```wzi no-parse
import std.secrets

struct Session {
    id: String
    token: Secret
}

fn open_session(source: secrets.Source, id: String) -> Session uses secrets {
    Session(id: id, token: secrets.token(source, 32))
}

fn verify(session: Session, presented: String) -> Bool {
    secrets.equal(session.token, secrets.wrap(presented))
}

test "a presented token verifies only against its session" (caps: Caps) {
    let session = open_session(secrets.source(caps), "s-1")
    let good = secrets.expose(session.token).unwrap()
    assert verify(session, good)
    assert !verify(session, "not-the-token")
}
```

The second is the attenuation witness of M2-S5. It shows a recipient that holds less than its sender
and cannot widen it:

```wzi no-parse
fn count_rows(data: fs.Dir) -> Result<Int, fs.Error> uses fs.read {
    let text = try data.read_text("metrics.csv")
    Ok(text.lines().count())
}

fn report(caps: Caps) -> Result<Int, fs.Error> uses fs.read {
    let data = try fs.read_only(caps, "./data")
    let worker = spawn count_rows(delegate(data))
    worker.join()
}

test "a read-only recipient cannot write and cannot leave its root" (caps: Caps) {
    let data = fs.read_only(caps, "./fixtures").unwrap()
    assert data.write_text("x", "y").is_err()
    assert fs.read_only(data, "../secrets").is_err()
}
```

## Decision

**A capability is an ordinary `pub opaque` value owned by the module that mints it, and narrowing it
is a function of that module, overloaded on its first parameter.** The root is `Caps`, and each
effect namespace owns the value it hands out: `fs.Dir`, `net.Host`, `env.Vars`, `time.Clock`,
`random.Source`, `io.Console`, `process.Runner` and `secrets.Source`. An attenuator takes the root or a
value of its own type: `fs.read_only(caps, path)` and `fs.read_only(dir, path)`, `fs.read_write`,
`net.host(caps, name)` and `net.host(host, port)`, `env.vars(caps)` and `env.only(vars, names)`,
`time.clock(caps)`, `random.source(caps)`, `io.console(caps)`, `process.runner(caps)` and
`secrets.source(caps)`. A call such as `dir.read_text(p)` resolves to `fs.read_text(dir, p)` through
the type's home module ([ADR-0092](0092-dot-calls-reach-the-type-s-home-module.md)). `caps.fs.x` and
`caps.with` leave the design. A narrowing that can fail returns a `Result`, and every minting module's
error enum gains `Denied(Denial)`; a denial is never a panic. `Enforcer` is the prelude enum
`LanguageCheck | HostEnforcement | ComponentIsolation | TrustedNative | Unsupported`, and `Denial` is a
`Data` and `Show` struct `{ operation, required, granted, enforcer }` whose message reads "the
capability you hold does not include {required}; it holds {granted}". Rights live in the value, not the
type: an `fs.Dir` holds a subset of `{fs.read, fs.write}` and a target, the language check proves the
call may carry the effect, and the host checks possession at admission. Every capability value is
`Copy` and not `Transfer`, except those that own an OS handle: `fs.File`, `process.Child`,
`process.Pipe`, `net.Listener` and `net.Socket` are `opaque resource`s with a built-in `close`, and
are `Transfer`. The file resource is named `fs.File`. A launch's scoped grant (`--allow
fs.read:./data`) stores its bound as text on the root entry and touches no host state; the first
attenuation opens the bound, then opens the requested path through it with beneath-resolution (cap-std's
`openat2` with `RESOLVE_BENEATH` on Linux, component-wise opens elsewhere, Windows included). A lexical
escape (`..`, an absolute path) is `Denied` before any host call, a symlink escape is `Denied` with
enforcer `HostEnforcement`, and a host that cannot give beneath-resolution reports `Denied` with enforcer
`Unsupported`. Crossing a task boundary takes one visible call: the prelude's `delegate(cap) ->
Delegated<C>` is an opaque linear `Transfer` nominal and `receive(d) -> C` unwraps it, so `spawn
f(delegate(dir))` runs, `spawn f(dir)` is refused naming `Delegated`, and `Channel<Caps>` stays refused.
Spec/11 line 207 becomes "a capability crosses only inside `Delegated<C>`"; `delegate` is pure and an
audit event. `revocable(cap) -> (C, Revoker)` returns a forwarding caretaker and an opaque resource
whose `close` revokes; every capability-taking primitive checks the caretaker chain in the same
scheduler turn as the host request, with no suspension between, so a submitted operation completes and
is not undone. A test block may declare one parameter, `test "name" (caps: Caps) { ... }`, and receives
a root minted per block from that block's canonical ground effects, mirroring the entry ABI; this is the
one new syntax of the record, an exception to the closed faucet of G-055 in the way
[ADR-0164](0164-a-query-reads-its-receiver.md) was. **Trace rule:** an attenuation that opens a handle
is one driver request and one trace event; pure narrowing (`net.host`, `env.only`, `time.clock`,
`delegate`, `revocable`) emits none; handle ids come from a per-run counter in both driver modes, so
`--seed` replay is byte-equal. Decoding never yields a capability, a handle or a `Secret`. The
ADR-0123 and ADR-0129 sentences read together: the root stands for the checked need, a
capability-native host materializes it from the loader's handles, and a loader that passed fewer handles
than the need refuses the launch exactly as `--deny-all` does.

## Rejected

- **Keep `caps.fs.read_only(p)` through a privileged accessor.** It reads well, and it needs a `Caps`
  the compiler may open when no other type can be. That breaks the single mechanism spec/09 states and
  makes the capability runtime the one consumer of a representation the language denies everyone else.
- **`caps.with(...)` or a `with` block.** It adds a binding form for what an overloaded function says in
  one call, and a user-constructed value in the `with` position could mint outside the root. The same
  reason strikes the `with time = FakeClock(...)` mocking sketch in spec/01, spec/13 and
  `design/effects.md`: an opaque `time.Clock` cannot be user-constructed, and the simulation driver is
  the mechanism ([ADR-0030](0030-deterministic-simulation.md)).
- **Make every capability type `Transfer` by copy, with an audited crossing.** It removes the wrapper
  and makes a leaked directory look like a passed one at the `spawn` site, which is the hazard spec/11
  line 207 closes. The wrapper makes the crossing one visible call.
- **One type per right (`ReadDir`, `WriteDir`).** Rights multiply types and force a conversion at every
  narrowing. A subset in the value gives one denial shape, and the check is the call's effect row.
- **A test root minted from ambient authority.** A test would then pass under authority its own checked
  need does not carry, so the least-authority proof would not hold in the place programs are tested.

## Interactions

- **Memory:** a `Copy` capability that holds a host handle is a reference-counted driver handle released
  when its last reference drops. That is the runtime's representation, and not a resource
  ([spec/12](../spec/12-resources.md) governs declared resources only). `fs.File` and the other
  resources follow the ordinary lifetime rules: a normal return, a failing `try`, a panic, a
  cancellation, a resource limit and termination each close a live one exactly once.
- **Effects:** every attenuator and capability-taking primitive carries its effect as before, and pure
  narrowing carries none. `uses` and `wzi capabilities` are unchanged, and the manifest still derives
  from inferred effects.
- **Authority:** this record replaces layer 2 of [design/authority.md](../design/authority.md).
  `Denial` and `Enforcer` are what
  [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md)'s audit report prints
  per operation.
- **Concurrency:** `Delegated<C>` is the crossing. A `Revoker` closed at scope exit ends delegated
  authority, which is what the witness means by running "under a scope".
- **Tooling:** `wzi test` hands a block its root under the same two launch flags as `main`; the
  formatter, the language server and `wzi capabilities` learn the parameter form.
- **Native and component boundaries:** the native tier routes capability operations through attributed
  VM fallback until it lowers them. A component receives a capability only through a generated binding
  ([ADR-0128](0128-there-are-two-foreign-boundaries.md)) and records `ComponentIsolation` as the
  enforcer.
- **Self-hosting:** none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). The change widens what programs may
say (attenuation, `Delegated`, a test parameter) and refuses nothing that parsed before; the sketches
that used `caps.fs.read_only(p)` were never accepted programs. There is no epoch
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

## Acceptance

Task A1 of the M2 plan holds this record to executable checks on both engines.
[`crates/wizc/tests/capabilities.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/capabilities.rs) covers a test block that receives its block's canonical root; a
read-only recipient that cannot write and keeps reading only within its root after the sender retires;
`spawn f(dir)` refused naming `Delegated`, `spawn f(delegate(dir))` running with one `delegated` audit
event, and `Channel<Caps>` still refused; one attenuation emitting exactly one trace event with a
byte-equal `--seed` replay; and a table-driven check that no path leads from an absent capability to an
effect, where every effect-carrying built-in either has ambient provenance or takes a capability nominal
first and none returns one unless its first parameter is one or `Caps`.
`crates/wizc/tests/capability_threats.rs` covers escape by `..`, an absolute path and a symlink being
`Denied` before any forbidden read, with metadata naming the opened object (C10); revocation before, at,
during and after admission across two aliases and a stored callback, with the `Revoker` closing once
under cancellation (C07); and decoding yielding no capability, handle or `Secret` (C06).
`crates/wizc/tests/host_files.rs` covers the `fs.File` lifetime matrix. The research gate is G-072's
threat model on the evidence tag, which this record answers for C03, C06, C07, C08 and C10.

## Rationale

The object-capability literature offers one design that survives scrutiny, and the language already has
its parts. Swasey, Garg and Dreyer
([OOPSLA 2017](https://dl.acm.org/doi/10.1145/3133886)) verify sealing, the membrane and the caretaker
as the patterns that give attenuation and revocation, and a caretaker forwarding to its target is
exactly `revocable`. [Austral](https://austral-lang.org/) makes capabilities linear values with the root
as the only built-in, and [Capsicum](https://www.cl.cam.ac.uk/research/security/capsicum/) provisions
authority at the entry point and leaves no ambient authority. Wizzy takes both, with `Copy` as the
default because unforgeability and not linearity is the security property
([design/authority.md](../design/authority.md) lines 92-97), and linear only where an OS handle's
protocol state is part of the authority. Directory confinement is
[cap-std](https://github.com/bytecodealliance/cap-std)'s job: one atomic open beneath a directory,
because re-resolving path text is the time-of-check-to-time-of-use gap. Its documentation says it is not
a sandbox for untrusted Rust code, which holds here because the untrusted code is Wizzy and can name a
path only through a `Dir`. Overloading on the first parameter is not new
([ADR-0037](0037-surface-forks.md) section 2), and the least new mechanism wins.

## Revisit if

Programs routinely thread a dozen capability parameters through call chains, which would reopen the
implicit-parameter sugar [ADR-0009](0009-layered-authority.md) names as its tuning knob. Or a program
needs to cross a task boundary with a capability in a way `Delegated<C>` cannot express, such as a
shared revocable view, which would reopen the `Transfer` choice.

**Amended 2026-11-10.** The Program's `count_rows` takes `data: Delegated<fs.Dir>` and calls
`receive(data)`, as the Decision's `delegate(cap) -> Delegated<C>` and `receive(d) -> C` require; the
sketch's `data: fs.Dir` parameter does not type-check against them. `revocable` applies to a capability
whose operations already return a `Result`, so a revoked holder sees `Denied` where it already handles
failure: `fs.Dir` in M2 and `net.Host` with M2-S4. Console, clock, random and environment capabilities
are withdrawn structurally, by ending the task or scope that holds them, because giving infallible
operations an error channel would burden every caller for a rare event (owner decision 2026-11-10).

**Amended 2026-11-16 by [ADR-0211](0211-a-function-type-with-no-uses-holds-no-capability.md).**
"Crossing a task boundary takes one visible call" holds for function values as well: a closure takes
a function type written without `uses` only when none of its own captures meets a crossing clause,
so a function value a task may receive holds no capability, and a capability reaches a task only
inside `Delegated<C>`, as a value.

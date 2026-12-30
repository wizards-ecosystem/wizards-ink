# Wizzy Spec, 13. Effects (v0.2)

This chapter defines effects: what a `uses` clause promises, how it is checked, the rows on
function types, and how an effect is declared.

Decision: [ADR-0008](../decisions/0008-effects-dial-3.md), with
[ADR-0034](../decisions/0034-effect-versioning.md) on versioning and
[ADR-0038](../decisions/0038-signature-disclosure.md) on what gets written into source,
and [ADR-0080](../decisions/0080-uses-projects-nominal-captures.md) on the full capture
summary and its authority projection, with
[ADR-0103](../decisions/0103-uses-merge-is-base-aware.md) governing semantic merges.
Design and rationale: [design/effects.md](../design/effects.md).

An **effect** in source is a nominal authority kind a function may exercise: `io`,
`fs.read`, `fs.write`, `env`, `time`, `random`, `secrets`, `net.connect`, `net.listen`,
`proc` and `process`
([chapter 9](09-modules.md#standard-surface-inventory)). A function's `uses` clause names
the authority projection of its full capture summary, and the clause is a **promise**,
which is the whole of why it is written down at all. `random` is the authority to draw
from a seeded, replayable generator, never a secure one: what `std.random` promises is
stated with its inventory ([prelude inventory](prelude-inventory.md)). The secure source
is `std.secrets` under the sibling effect `secrets`, which never rolls up under `random`
([ADR-0139](../decisions/0139-secrets-are-minted-under-their-own-effect.md)).

```wzi
fn score(user: User) -> Int {
    user.points * 2
}

fn shout(message: String) uses io {
    print(message)
}
```

`score` has no clause. **A bare signature is a promise that the function exercises no
authority.** It is not by itself a proof of referential determinism: channel state,
suspension, termination, and unknown recovery are separate derived facts.

## Private clauses are checked in both directions

Claiming less authority than a body reaches is always an error. On a non-public function,
claiming more is stale implementation detail: it spreads upward through private callers
and obscures what the current program does. Public compatibility ceilings are the
deliberate exception described below.

```wzi
fn missing(s: String) {          // error[missing-effect]: uses io but does not say so
    print(s)
}

fn dead(n: Int) -> Int uses io { // error[dead-effect]: claims io but never uses it
    n
}
```

Authority is **transitive**: a function has the union of what it exercises itself and what
everything it calls exercises. The compiler computes that across the whole call graph,
including through recursion, and holds a non-public clause to exactly it.

## The full capture summary

The same analysis retains facts that do not belong in source syntax: nominal origin and
whether authority was ambient, captured, or supplied through a parameter; higher-order
capture variables; `state`, `suspend`, `nondeterministic`, `terminate`, and `nonportable`
facets; an internal allocation facet whose complement is the displayed `fip` clause; and an unknown/top bit for
unresolved marks and calls. Hover, `wzi effects`, `wzi capabilities`, function-value checking
and query eligibility consume that summary. The package manifest design also draws on this
analysis
([design/authority.md](../design/authority.md)).

Launch admission with `--allow` and `--deny-all` checks the host operations and native
bindings reachable from the entry in the verified image. The reached operations determine
the root's effects, so a reserved source effect requires a grant only if the image reaches
an operation carrying it. A reached ambient operation requires an unscoped grant for its
effect in a restricted launch
([ADR-0237](../decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)).

`uses` projects only nominal authority kinds, including authority exercised through a
handed capability. A channel operation adds behavior facets but no authority kind. A
security or compatibility query that reaches unknown reports an incomplete answer and
never silently under-approximates.

`ambient` is a provenance in inferred summaries and a marker effect an exported function may declare as
its ceiling, as `inferred` and `declared` relate for every other effect
([ADR-0246](../decisions/0246-an-exported-conformance-is-an-authority-boundary.md)).

## `wzi fix` maintains clauses

`wzi fix` inserts a missing clause, deletes a dead one, and rewrites one that is spelled
uncanonically, in the root package only, and writes nothing if a fix would introduce an error
([ADR-0205](../decisions/0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md)). The compiler always knows the inferred authority projection, so the diagnostic for a wrong
clause is one keystroke from correct.

`uses` is written into source because a caller depends on it, even though the compiler
could infer it ([ADR-0038](../decisions/0038-signature-disclosure.md)).
Facts the compiler infers and nobody promises, such as an allocation badge or a dataflow label,
are shown on hover and in `wzi effects`, and are *not* written into the file. Writing one
by hand is how a fact becomes a promise, and then the compiler holds you to it.

## Canonical spelling of an effect set

Effect declarations are nominal module items displayed through a dotted hierarchy.
`fs.read` and `fs.write` roll up to `fs`, and `uses fs` grants both members of the sealed
module interface:

```wzi
fn both(path: String) uses fs {       // not `uses fs.read, fs.write`
    let _ = fs.read_text(path)
    let _ = fs.write_text(path, "x")
}
```

A clause is checked against its canonical set: rolled up when every effect under a
namespace applies. Writing `uses fs.write, fs.read` is `uncanonical-effects`, with the fix.
The checker does not read a clause's order, since a set has none; `wzi fmt` sorts it, so
`uses io, fs` checks and formats to `uses fs, io`. One spelling per set is what lets
`wzi fmt`, which sorts, and `wzi fix`, which rolls up, agree without the formatter knowing
anything about effects. The semantic merge driver handles independent clause maintenance with a
base-aware set merge; it deliberately conflicts when combining public additions would
create compatibility headroom neither side approved
([ADR-0103](../decisions/0103-uses-merge-is-base-aware.md)).

Only a *namespace* rolls up. Membership is sealed by the compiled module interface; adding
a public child is an authority/interface change rather than a silent widening of old
source. Equal text declared by unrelated modules is not equal authority. `fs` is a
namespace, so `fs.read` and `fs.write` render as `fs`; `io` is an effect a primitive
carries, so a hypothetical `io.ask` would never render as `io`; otherwise a body doing
real `io` could hide behind a name it invented.

## Function parameters are effect-polymorphic

A bare `fn(A) -> B` in **parameter position**, by value or `read`, carries whatever the
function passed to it carries. Nothing is written, by anyone:

```wzi
fn run(f: fn()) {                 // no clause, and not pure
    f()
}

fn main() uses io {
    run(fn() { print("hi") })     // `run` is io *here*
}
```

`wzi effects` says so directly: `run: inferred: authority-free + whatever f does`. Adding `uses io` to `run`
is `dead-effect`, because `run` does no `io`; its argument does, at each call site that
passes one.

A bare `fn(A) -> B` in **data**, meaning a struct field, a return type, an `inout`
parameter or a constant's annotation, means authority-free. Storing or returning an
effectful function there is `escaping-effectful-fn`, and the function type that admits it
writes a row.

Behavior facets remain exact while a concrete value is flow-sensitive. Erasing one behind
a structural annotation makes its facets unknown, which the summary of a call through the
annotation records as every behavior facet; a query-safe context then
rejects it rather than assuming the value cannot suspend or observe state.

## A function type carries a row

A function type writes the authority a call of it may exercise after its result:
`fn(Request) -> Response uses io`, or `uses (fs, io)` for more than one, its comma
parenthesised so it cannot be read as a parameter separator. That **row** is written by
hand, because `wzi fix` does not write rows, and it is held to the one canonical spelling
a clause has (`uncanonical-effects`). What a bare `fn` type means depends on where it is
written:

| Where | Bare `fn(A) -> B` means |
| --- | --- |
| The top of a declared by-value or `read` parameter's type | Whatever the argument does: the parameter is capture-polymorphic and forwards its argument's summary |
| An `inout` parameter, a struct field, an enum payload, a result, a type argument, a constant's annotation, anywhere nested | The empty row: authority-free |
| An annotation inside a body | A row the compiler infers from the function values that reach it |

A `transfer fn(A) -> B` parameter forwards the argument's row as a bare by-value `fn`
parameter does. It also requires a call-site proof that the callback can cross into a task;
the proof concerns captures, not the effects its call exercises
([ADR-0247](../decisions/0247-a-transferable-callback-keeps-its-effects.md)).

A function type with an empty row also holds no capability: a closure that captures one cannot
take the type ([ADR-0211](../decisions/0211-a-function-type-with-no-uses-holds-no-capability.md)).

An `inout` parameter is a place its caller keeps, not a forwarded position
([ADR-0169](../decisions/0169-an-inout-function-parameter-has-a-fixed-row.md)): the caller's
place and the parameter share one fixed row, a function written into the slot is held to
it, and a call through the slot exercises it. A constant is stored data whose type is
settled before any body reads it. Written with an annotation, the constant has that type;
written without one, each row in its type is the union of the rows of the function values
its initializer holds. Its initializer, like a default argument's, holds each function
value to the row of the position it flows into
([ADR-0169](../decisions/0169-an-inout-function-parameter-has-a-fixed-row.md)). A body that
names a constant, or calls a function and leaves out an argument that has a default, reaches
every function the value holds, through any constant it names in turn: their foreign evidence
and their ambient uses join the body's summary as naming each function would, and a call
through the value exercises its type's row as before.

Rows are ordered by inclusion, and that is the only subtyping in the language
([ADR-0037](../decisions/0037-surface-forks.md) section 4). A function value whose
authority fits a row flows where that row is expected: an authority-free function fits
`fn() uses io`, and `fs.read` fits `uses fs`. The order applies wherever a function
value flows, into a field, a list, an argument, a result or a generic type argument,
and is covariant in a function type's result and contravariant in its parameters.
Types inside other constructors are invariant: a `List<fn()>` is not a
`List<fn() uses io>`. The arms of an `if` or a `match` that produce function values
join at the union of their rows: each arm is held to the row of the position the
branch's value flows into, and a binding written without a row takes every arm, so a
call through it exercises their union. Only a function type's own row joins; rows nested
in its parameters or result must agree between arms.

```wzi
struct Route {
    path: String
    handler: fn(String) -> String uses io
}

fn logger(prefix: String) -> fn(String) -> String uses io {
    fn(path) {
        print("{prefix} {path}")
        path
    }
}

fn echo(path: String) -> String {
    path
}

fn main() uses io {
    let routes = [
        Route(path: "/a", handler: logger("visit")),
        Route(path: "/b", handler: echo),
    ]
    for route in routes {
        print(route.handler(route.path))
    }
}
```

`logger` has no clause: calling it exercises nothing, and the closure it returns holds
`io`, which its result type's row admits. `main` calls through the field, and a call
of a value whose type has a row exercises that row's authority, supplied by the value,
with every behavior facet, because which function the value holds is not known. A call
through a constant is such a call: `let say = print` makes `say` a
`fn(String) uses io`, and `say("hi")` exercises `io`.

Each function value is held to the row of the position it flows into
(`escaping-effectful-fn`): its inferred authority must fit, it may not forward a bare
parameter it cannot name, and a public function is held to its declared ceiling,
because its body may grow into it. A value whose summary is unknown, from a `???`
hole, an unparsed mark or a call nothing resolves, fits no row (`unknown-authority`),
and a function type nested inside another whose row does not fit by the order above is
`row-exceeded`.

A function that passes a resource by value includes its close's effects even when the
callee only returns it. If the call cannot enter, the caller still owns the argument and
closes it ([chapter 12](12-resources.md#every-exit-cleans-up)). Borrowing a place for
a `read` parameter transfers no owner.

The compiler keeps the authority a function retains apart from the authority calling it
exercises. A function that stores, returns or passes a function value records that
value's authority with `retained` provenance; it is not part of the function's own
`uses`. `wzi effects` prints, under each function, where each effect enters it: the call
that exercises it, the argument a forwarding callee calls, the `close` of a resource the
function owns, borrows `inout` or hands to a call, the contract of the foreign member it
wraps, or the function value that retains it without the function calling it
([ADR-0243](../decisions/0243-wzi-effects-says-where-each-effect-enters-a-function.md)). A function value is never serialized: function types meet no derived trait but
`Copy`, so neither `Transfer`, which a channel and a task result require, nor `Data`,
which `Shared` requires, nor `Show` admits one.

## `pub` may reserve headroom

A `pub` function may claim an effect it does not yet use. Its clause is its public API,
and widening one later is a breaking change for every caller
([ADR-0034](../decisions/0034-effect-versioning.md)), so a library may reserve room:

```wzi
pub fn later(n: Int) -> Int uses io {
    n
}
```

This is not `dead-effect`, and it is not silent either: `wzi effects` renders it
`later: inferred: authority-free (declared ceiling: io) (reserves io)`. Reservation is
only for `pub`; inside a module, a dead clause is a dead clause.

An interface requirement's clause is a ceiling of the same kind: every implementation's
inferred authority fits under it, checked where its conformance is declared
(`ceiling-exceeded`), and a call through a bound carries the ceiling as its authority, with
every behavior facet ([chapter 10](10-traits.md#calling-through-a-bound)).

The same inclusion order decides whether changing a row in a public signature keeps every
existing use valid. A function type's row is covariant in a result, so a returned
function's row may narrow and widening it breaks callers; it is contravariant in a
parameter, so narrowing a callback parameter's row refuses arguments callers already
pass, and widening it still admits them but widens the function's own authority wherever
it calls the callback, which [ADR-0034](../decisions/0034-effect-versioning.md) makes a
major change. A row in a `pub` struct field or an interface requirement is read by
one side and supplied by the other, so any change to it breaks one of them. The compiler
separates the directions only for a function's own `uses` ceiling: the interface queries report any other
changed signature, rows included, as `breaking`, and the authority-transition query reports it as unassessed
([tooling](../design/tooling.md#interface-queries)).

## Child processes

`std.process` declares the top-level effect `process`: `process.spawn`, and the parking calls
`process.read`, `process.write` and `process.wait`, carry it, and so do `liveness` and
`terminate`. `terminate` acts only on a process whose identity the host confirms: it answers success
for one that is gone, does nothing to one whose identity does not match, and is an error on a host that cannot
read a start time at all. A runner bounds both `terminate` and `liveness` as it bounds `spawn`: an
`Identity` is a plain record anyone can write, so each acts only on the identity of a live child
this runner started and `process.identity` named, and answers any other with `Denied`, as `spawn` does, without
asking the host. Every `process.runner(caps)` call mints its own runner: a copy of a runner is the
same runner, and a second one never acts on the first one's children. Closing a child forgets its
identity, so `terminate` or `liveness` on a closed child's identity is `Denied` too. `liveness` returns `Result<Liveness, process.Error>` for that reason. `proc` stays termination only and is carried by `exit`; `--allow process` does not grant
`proc` or the reverse. `process` is full-authority equivalent in a manifest, `exit` is not. The
scoped grant `--allow process:<executable>` bounds the executable `process.runner` lets
`process.spawn` start, compared as written; any other executable is `Denied`. A child runs with
the host's authority: a restricted launch that grants `process` prints `warning[unconfined-child]`
on stderr before `main` runs and proceeds
([ADR-0186](../decisions/0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md)).

A call that waits on the host (`process.read`, `process.write`, `process.wait`, `sleep_ms`) parks
only its task; the scheduler runs the others and the driver reports the completion
([ADR-0185](../decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md),
[design/concurrency.md](../design/concurrency.md#host-waits)).

## Ambient authority stops at a package boundary

An exported function of a dependency that reaches a convenience form such as `fs.exists(path)`,
which acts on the host without a capability, must say so. Without `ambient` in its ceiling it
is `error[ambient-across-boundary]`, which names the effect reached and two fixes: take the
module's capability type as a parameter (`fs.Dir` for the filesystem), or declare `ambient`.
An implementation in a `conform` block is exported when its type and interface are public.
The diagnostic is reported in the importer, and `wzi fix` there names the package that owns the
file and writes nothing in it, since it writes only the root package
([ADR-0205](../decisions/0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md)); the
dependency's owner declares `ambient`.

```wzi
import std.fs

pub fn present() -> Bool uses ambient, fs.read {
    fs.exists("config.txt")
}
```

`ambient` is registered as an effect that no primitive carries, so a written clause
introduces it. It marks the package boundary in source and in `wzi capabilities`, but
adds no grant at launch. The launch reads the reachable host operations from the
verified program. A restricted launch grants the effects those operations reach;
`--deny-all` refuses any reached host operation. The root package and private functions
are exempt from the boundary rule, and an exported function that reaches ambient authority
through a private callee is covered ([ADR-0246](../decisions/0246-an-exported-conformance-is-an-authority-boundary.md),
[ADR-0237](../decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)).

## Network access

`net` is a namespace of two effects, as `fs` is: `net.connect` for a program that calls out and
`net.listen` for one that accepts connections, so a manifest says which. `uses net` covers both.
`net.connect(host, port)` carries `net.connect`, `net.listen(host, port)` and `net.accept` carry `net.listen` and park, and
`net.host`, `net.name`, `net.local_port`, `net.read`, `net.write` and `net.shutdown_write` carry none:
possession of the `net.Host`, `net.Listener` or `net.Socket` a call began with is the authority. `net.Host`
names a host and never resolves it; `net.Listener` and `net.Socket` are resources, `Transfer`, closed
exactly once, so a connection moves into its own task.

The scoped grant is `--allow net:<host>[:<port>]`, `net.connect:<host>[:<port>]` or
`net.listen:<host>:<port>`, where `<host>` is a name, an address, or `[address]` in brackets. `net.host`
returns `Denied` for a name no grant spells, and the `Host` it returns holds only the rights and ports
its grants name. A `net:<host>` grant with no port admits connecting to any port of that host and no
listening, because a listen grant names its port. A connection is admitted at the address it reaches, not the name it was asked for: the
driver resolves the host, admits every candidate address before it connects to one, and admits the peer
it reached. A host spelled as a name with an ordinary grant never reaches a loopback, link-local,
private, unspecified,
shared carrier-grade, multicast or reserved address; an IPv6 address that embeds an IPv4 one (mapped,
translated `::ffff:0:a.b.c.d`, compatible, NAT64 `64:ff9b::/96` or 6to4) is judged by the IPv4
address, and the local-use NAT64 prefix `64:ff9b:1::/48` is internal as a whole. A host spelled as an
address reaches that address and no other. The refusal is `Denied`, names the address, and happens on every resolution, so a name
that answers differently the second time is checked the second time
([ADR-0188](../decisions/0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md)).
`--allow net.connect:private@<host>[:<port>]` admits loopback and private answers for the named
host, with the same optional port bound. It does not admit link-local, unspecified, shared
carrier-grade, multicast, reserved or local-use NAT64 answers. The driver checks every candidate
and the connected peer. The private grant covers only its named host and does not change the
public address rule of an ordinary scoped or unscoped grant
([ADR-0259](../decisions/0259-a-private-name-grant-admits-its-resolved-addresses.md)).
`revocable` covers `net.Host`, whose operations return a `Result`; a `net.Socket` or `net.Listener` obtained
from it carries the same revocation, so once the revoker fires every later `read`, `write`, `shutdown_write`
and `accept` on it returns `Denied`, and `close` still works. `net.listen` takes the `net.Host` that holds the
listen right for the port, as `net.connect` takes one that holds the connect right, so a package handed only
a narrowed host can listen on exactly what it was given.

`net.accept`, `net.read`, `net.write`, `net.connect` and the resolution inside it park only their task.
A read returns at most `max` bytes and an empty read is the end of the stream; a write returns the count
the host accepted. There is no TLS: `std.http` accepts the scheme `http` only.

## A component's authority is its handed callables

A call into a [component](15-foreign-boundaries.md#instantiating-a-component) can run any callable
its instance was handed, so the wrappers of its exports, its resources and `instantiate` exercise
the union of the declared imports' `uses` rows and a caller needs that authority. Each
callable handed over is held to the row of its import (`fn(String) uses io`), and one that may
suspend is refused where it is handed over. What the guest's own instructions can do is not
an effect: the boundary gives it nothing else to call, and the class is `component-enforced`
(`wzi capabilities` prints it).

## A binding's authority is its written row

A call into a [binding](15-foreign-boundaries.md#calling-a-binding) exercises the `uses` row its
function writes (absent means none) and the row of each callback type it takes, and nothing is
inferred beneath them: the contract is trusted. The class is `trusted-native`, or `opaque-native`
when the header says `trust opaque-native`, which is reported as full-authority-equivalent
(`wzi capabilities` prints it). The class is reported and grants nothing: a restricted launch
runs a binding of either class only when a `native:` grant names it
([chapter 15](15-foreign-boundaries.md#evidence)). A callback handed to a binding is held to its own row and refused
where it is handed over if it may suspend (`callback-suspends`).

## What is not an authority effect

**Panics are not effects.** A panic is a bug (an overflow, an index out of bounds, a failed
`assert`), and a `panics` clause would end up on nearly every function and prove nothing.
Recoverable failure is already visible in the type, as `Result`
([chapter 7](07-errors.md)).

**Suspension is not a `uses` label.** The compiler tracks possible suspension as the
`suspend` behavior fact in its full summary. A function has it when it may park: it
calls `join`, a channel's `send` or `receive`, a suspending builtin, or a function
that has it, or it evaluates `spawn`, because the enclosing `scope` waits for the task
before it exits. Callable queries and editor text expose that fact, and `wzi effects` prints
the line each function's suspension comes from; trace and profiler reports distinguish actual parking from scheduling at
fuel checkpoints. An absent `suspend` fact does not prevent a scheduling turn or bound
the duration of a synchronous host callback
([tooling observations](../design/tooling.md#runtime-observations)).
[ADR-0078](../decisions/0078-contracts-use-clauses-not-closed-syntax.md) supersedes
`@nosuspend`: a context requiring non-suspension must use the inferred predicate,
with no source annotation. This is the accepted consumer contract, not a claim that
the current source language has a separate non-suspending function form.

**A `test` block needs no clause.** A test may do anything; it is not something another
function calls.

## Declaring an effect

The compiler hard-codes no effect list. An effect belongs to the module that declares it:

```wzi
pub effect ai
```

It may be declared once per owning module, and `pub` exports the name. A dotted declaration
creates prefixes in that module's nominal effect tree; it does not extend an equal-spelled
tree from `std` or another module. This lets a third-party library extend the system
without impersonating another module's authority or requiring a compiler change.

## Secrets

`std.secrets` mints and handles `Secret` values, and `secrets` is a top-level effect beside
`random`: no clause, manifest or `wzi capabilities` row folds one into the other, and
`--allow random` does not cover it. `token(n)`, `bytes(n)` and `int(low, high)` carry
`secrets`; each also takes a `secrets.Source` first, which `secrets.source(caps)` narrows
from the root like any capability ([ADR-0184](../decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md)).
`wrap`, `wrap_bytes`, `equal`, `expose` and `expose_bytes` handle a value and carry no
effect.

| Call | Answers |
| --- | --- |
| `token(n)` | a `Secret` holding the URL-safe text (RFC 4648 section 5, no padding) of `n` host random bytes |
| `bytes(n)` | a `Secret` holding `n` host random bytes |
| `int(low, high)` | an `Int` in `low..=high`, every value equally likely; `low > high` panics |
| `wrap(text)`, `wrap_bytes(data)` | a `Secret` holding a value that arrived from outside |
| `equal(a, b)` | whether the bytes agree; it reads every position of the longer operand whatever the first difference |
| `expose(secret)` | `Result<String, Utf8Error>`, the only way a secret becomes text, so a review can find every such place |
| `expose_bytes(secret)` | the bytes as `Bytes` |

`n` runs from 0 to 1,048,576; outside that the draw panics. `Secret` is `Copy` and
`Transfer`, so a handler closure captures it and a task receives it. It is not `Eq`, `Ord`
or `Hash`, and it is neither `Data` nor `Json`, so it cannot be compared, ordered, keyed
or serialized. `{secret}` renders `<redacted>`, as does every other place a value is shown.
`==` and `!=` on one is `error[secret-equality]`, which names `secrets.equal`. A last
reference to a secret zeroes its bytes behind a compiler fence, on every backend.

```wzi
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
```

The simulation twin draws from a stream seeded by `--seed` and independent of both the
`random` stream and the scheduler's, so a seeded run replays its secrets; a production run
reads the host's secure source and never repeats. The effect trace names a draw as
`secrets.bytes:32=><redacted>`. A run whose observation reports hold a draw publishes them
readable by their owner only: a mode `0600` file on Unix and a protected owner-only DACL on
Windows, and on a host with neither the publication fails as `Unsupported`.

The runtime remembers distinct texts of at least 12 UTF-8 bytes passed to `wrap` or
returned by `expose`. A panic message, `Fault.message()`, `summary()`, `report()`, `site()`
and the error returned from `main` show `<redacted>` where one occurs. All tasks in a
run share a limit of 1,024 texts and 1 MiB of text. If adding a text would exceed
either limit, the rest of the run shows `<redacted>` for each whole diagnostic string
of at least 12 bytes ([ADR-0251](../decisions/0251-failure-reports-keep-secret-text-hidden-at-capacity.md)). This
protection covers exact text. A program that prints a plain copy prints what it wrote.

`std.crypto` is ordinary Wizzy on wrapping arithmetic: `sha256(data)`, `sha512(data)`,
`hmac_sha256(key, data)`, an incremental `Sha256` from `sha256_start()` with
`update(&hash, data)` and `finish(hash)`, and Ed25519 as RFC 8032 defines it:
`ed25519_public_key(seed)` and `ed25519_sign(seed, message)` take the private key as a
32-byte `Secret`, such as `secrets.bytes(32)`, and `ed25519_verify(key, message, signature)`
checks a signature. It carries no effect and makes no timing promise, so compare a MAC with
`secrets.equal(secrets.wrap_bytes(mac), secrets.wrap_bytes(expected))`; signing is not
constant-time, and the seed's bytes, once read out of the `Secret`, and the key material
derived from them are not zeroed. The FIPS
180-4, RFC 6234, RFC 4231 and RFC 8032 vectors are corpus programs run on the virtual machine
and in native code, and SHA-256's are checked whole and in pieces.

## What is not here yet

- **A user-declared effect cannot be performed.** `effect ai` declares the name and a
  `pub` signature may reserve it, but effects reach a function through *primitives*, and
  every primitive today is a compiler builtin (`print` carries `io`, `fs.read_text`
  carries `fs.read`, and the capability forms take a `fs.Dir`, `time.Clock` and the like). Nothing in Wizzy source can introduce `ai`, so a private function
  claiming it is `unperformable-effect`, distinct from `dead-effect`, because no body
  can reach it and dropping the clause would undo what the author meant.

  **It needs no new rule, only the primitives.** A `pub` signature may reserve the effect
  today under [ADR-0034](../decisions/0034-effect-versioning.md)'s headroom, and a
  capability value *is* a thing that performs an effect, so a primitive, or a component boundary
  ([ADR-0026](../decisions/0026-interop-components.md)) that provides one, needs no
  further rule for it. The same wait blocks `examples/future/ai.wzi`, which declares
  `effect ai` and hands a capability to a client.
- **Capability-value mocking.** `with time = FakeClock(start: 0) { ... }` left the design:
  an opaque `time.Clock` cannot be user-constructed, and the simulation driver is the
  substitute ([design/effects.md](../design/effects.md)).

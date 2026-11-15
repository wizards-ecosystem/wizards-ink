# ADR-0203: Eight corrections close the M2 audit

- Status: accepted
- Date: 2026-11-15
- Amends: [ADR-0128](0128-there-are-two-foreign-boundaries.md) and
  [ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) in the
  clauses a binding states, [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) in
  which names are reserved and which handles carry revocation,
  [ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md) in what a
  runner may terminate and probe,
  [ADR-0188](0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md) in how a program listens
  and what an HTTP endpoint is,
  [ADR-0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md) and
  [ADR-0192](0192-package-integrity-is-identity-signature-and-drill.md) in what a release signature
  covers, and [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) in a fault's
  accessors

## Problem

The audit of M2 left eight findings that each needed a decision, because a record words the current
behaviour. Six weaken a boundary the record meant to draw. Two are surface the language carried and
nothing used. The owner decided all eight on 2026-11-15.

## Program

A package handed one narrowed host that must serve on it; a socket still open after its host was
revoked; a helper that receives an `http.Endpoint` and reads the host inside it; a narrowed runner
that terminates a process it never started; a mirror that edits the requirements of a version the
resolver reads and does not select; a module that declares its own `struct Secret`; a binding whose
`blocking unbounded` changes nothing; and `fault.incarnation()` beside `fault.restarts()`.

## Decision

1. **A program listens on a host it holds.** `net.listen(host, port)` takes a `net.Host` that holds
   the listen right for that port, as `net.connect(host, port)` does. The form that took the root
   `Caps` and a `net.Bind` is gone, and so is `net.Bind`. Admission stays at the resolved endpoint. A launch
   grant `net:<host>` with no port admits connecting to any port of the host and no listening, because
   listening names its port.
2. **A socket and a listener stop when their host is revoked.** Each carries the revocation chain of
   the host it came from, and an accepted socket carries its listener's. After a revocation `accept`,
   `read`, `write` and `shutdown_write` answer `Denied`; `close` still closes.
3. **An HTTP endpoint is opaque.** `http.endpoint(scheme, host, port, path_prefix)` is the one way to
   make an `http.Endpoint`, and it stores the host already narrowed to that port. A request or a
   redirect reaches that host and port under that prefix and nothing else; a redirect to another port
   is refused. Every other standard type that holds a capability or a resource was already opaque.
4. **A runner terminates and probes only what it started.** Each `process.runner` call mints its own
   runner. `process.terminate` and `process.liveness` act on the identity `process.identity` gave
   for a child that runner holds, and answer `Denied` for any other: a forged identity, another
   runner's child, or a child already closed. `liveness` therefore returns a `Result`.
5. **A release signature covers the package file.** An index row carries `manifest`, the SHA-256 of
   that release's `wzi.toml`, inside the signed bytes. A package file read without its tree, which is
   how the resolver reads the requirements of a version it does not select, is checked against it.
   Under a pinned key a row without the digest is `manifest-digest-missing` and a file that differs
   is `manifest-mismatch`. An unpinned registry requires no digest and checks one a row carries.
6. **`Fault` and `Secret` are reserved type names**, like the other built-in nominals. A program that
   declares either gets `reserved-type-name`.
7. **A binding states no `blocking` clause and no function `cleanup`.** Nothing acted on either, and
   a field nothing consumes is inert configuration. Each returns with the change that gives it a
   consumer. A resource's `cleanup`, which is called, is unchanged.
8. **A fault has `restarts()` and no `incarnation()`.** The two could not differ. A trace event keeps
   its incarnation number.

## Rejected

- **Keeping each as a recorded limitation.** Five of them let code do something the capability it
  holds does not grant. A limitation is the right record for a missing feature, not for a boundary
  that leaks.
- **Giving `blocking` a meaning now.** A native call runs to completion on its task with no scheduler
  turn (ADR-0195), so no behaviour exists for the field to select, and inventing one is a design of
  its own.
- **Keeping `net.listen(caps, Bind)` beside the new form.** Two ways to listen would keep the path
  that needs the root, which is the path this removes.

## Interactions

- **Authority:** points 1 to 4 narrow what a holder can do; nothing widens. A launch's
  `--allow net.listen:<host>:<port>` and `process:<executable>` grants read as before.
- **Effects:** unchanged. `net.listen` still carries `net.listen`.
- **Concurrency:** a revoked socket's parked read completes or is cancelled as before; the refusal is
  at the next operation.
- **Packages:** registries published before point 5 must be republished to be read under a pinned
  key. The lock format is unchanged.
- **Native and component boundaries:** point 7 removes two clauses from the binding grammar and
  nothing from what a call does.
- **Tooling:** the generated inventory loses `net.Bind`, `Fault.incarnation` and gains
  `http.endpoint`. The query service the frontends share now lives in the compiler library, which
  no record placed and none needs amending for.
- **Self-hosting, memory:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project is
affected. Each removed spelling is refused by an existing diagnostic: a type mismatch for
`net.listen(caps, ...)`, an unknown name for `net.Bind` and `incarnation`, and `foreign-unknown-clause`
for the two binding clauses.

## Acceptance

`crates/wizc/tests/host_net.rs` listens from a narrowed host and refuses a revoked socket's later
operations; `crates/wizc/tests/host_process.rs` denies a forged identity and admits a real one;
`crates/wzi/tests/supply_chain.rs` refuses a mirror that edits a superseded version's package file;
the HTTP service test and the benchmark workloads build their endpoints through `http.endpoint`; and
chapters 13, 14 and 15 state the surface.

## Rationale

A capability model is only as narrow as its widest handle. Each of the first five points was a place
where holding a narrowed thing gave more than the thing. The last three keep the language to what
it uses.

## Revisit if

A native call gains a scheduler-visible blocking mode, which brings `blocking` back with a consumer;
or a host needs to listen without naming a host, which this record does not provide.

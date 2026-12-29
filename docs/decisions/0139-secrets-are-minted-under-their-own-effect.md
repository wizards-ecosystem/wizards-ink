# ADR-0139: Secrets are minted under their own effect and crypto stays ordinary Wizzy

- Status: accepted
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (`std.secrets` has no deterministic scope to be refused in; simulation and replay follow `random` as written)
- Amended by: [ADR-0251](0251-failure-reports-keep-secret-text-hidden-at-capacity.md) (bounded failure redaction)
- Date: 2026-09-06
- Amends: [ADR-0028](0028-stdlib-scope.md) (the minting core gains `std.secrets`),
  [ADR-0030](0030-deterministic-simulation.md) (the twin rule names `secrets`),
  [ADR-0083](0083-one-runtime-driver.md) (the driver gains a secret draw when the module
  lands)

## Problem

`std.random` is replayable on purpose: under `--seed` every draw comes back, which is what
deterministic simulation needs and the opposite of what a secret needs. The
[2026-09-04 audit](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/security-audit-ledger-2026-09-04.md) (F-07) found that the
replayable source looked suitable for secrets, and the fix was a documented boundary plus a
promise: a separately named secure source, under its own effect, before `net`, because the
first network service mints a session token. The promise left three things open.

- **The name and what it bundles.** The candidates on file were `std.entropy`,
  `std.secrets` and `std.crypto`. The formal core already uses the word `entropy` for the
  driver operation behind the replayable stream ([core §P-DRIVER](../formal/core.md)), so
  that spelling would give one word two meanings on the two sides of the boundary the
  manifest exists to show.
- **Where cryptographic algorithms live and how they earn trust.** The downstream consumers
  need SHA-256 and HMAC-SHA256 with fixed-time verification. Code written in Wizzy runs on
  a virtual machine, a native backend and Wasm; none of them lets Wizzy-level code promise
  constant time, so a timing promise made in Wizzy would be a false claim.
- **What carries the secret.** A token held in a `String` prints through `{token}`, lands in
  an effect trace and a diagnostic, and compares with `==` in time proportional to the
  first differing byte.

## Program

- [ADR-0028](0028-stdlib-scope.md): the minting core is the trusted computing base and
  everything else, `std.crypto` included, is ordinary Wizzy checked like user code.
- [ADR-0030](0030-deterministic-simulation.md): every minting capability ships with a
  simulated twin, and a recording is an effect trace, not a seed.
- [ADR-0083](0083-one-runtime-driver.md): every host observation crosses one driver, with
  production and simulation modes added in the same change.
- [ADR-0009](0009-layered-authority.md): authority is layered, and a manifest is derived
  from inferred effects.
- [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md): `Bytes` is an
  ordinary value type, landing as G-049.
- [spec/13](../spec/13-effects.md) and the generated
  [prelude inventory](../spec/prelude-inventory.md): `random` is the authority to draw from
  a seeded, replayable generator, never a secure one.
- ROADMAP rows G-070 (capability-taking primitives over randomness among others), G-072
  (the threat model), G-079 (foreign-boundary evidence classes) and G-080 (the audit
  findings as regression gates).

## Decision

1. **`std.secrets` joins the minting core under the top-level effect `secrets`.** It is a
   sibling of `random`, never a child of it: no rollup, no shared prefix, no canonical
   rendering that folds one into the other. A `uses secrets` clause, `wzi capabilities` and
   the manifest name it apart from `random`, and `wzi capabilities` lists it as minted.
2. **The surface at landing** is `token(bytes: Int) -> Secret`, the URL-safe text of that
   many host random bytes; `int(low: Int, high: Int) -> Int`, the secret-grade twin of
   `std.random.int` with the same bounds contract; `wrap(text: String) -> Secret`, which
   takes a value that arrived from outside, such as a presented token, into a holder so it
   can be compared; `equal(a: Secret, b: Secret) -> Bool`, a fixed-time comparison; and
   `expose(secret: Secret) -> String`, the only way a secret becomes ordinary text, named
   so a review can find every such place. `bytes(count: Int) -> Secret` and an
   `expose_bytes` arrive with `Bytes` (G-049) and not before. `token`, `int` and `bytes`
   carry `secrets`; `wrap`, `equal` and `expose` are pure, because handling a value is not
   host authority.
3. **`Secret` is an opaque value type with four properties**, each enforced by the compiler
   or the runtime rather than by convention. It renders as `<redacted>` wherever a value is
   shown: string interpolation, `wzi` output, effect traces, diagnostics and test failure
   messages. `==` and `!=` on it are `error[secret-equality]`, and the diagnostic names
   `secrets.equal`. It is not orderable and cannot key a map, since a hash or an order is a
   comparison by another route; it moves between tasks like any value. Its storage is
   zeroed when freed, on every backend, as a property of the runtime's representation of
   it and not of user code.
4. **Determinism and simulation follow `random` exactly.** `secrets` is forbidden inside
   `scope deterministic`. The simulation driver's twin is seeded from a stream independent
   of both the replayable stream and the scheduler's; production never reaches the twin. A
   recording replays the recorded reply, as ADR-0030 decision 4 already requires, so a
   trace that holds a `secrets` reply is itself a secret: the runtime writes such a trace
   readable by its owner only and every printed rendering of it shows `<redacted>` for
   those events.
5. **`std.crypto` stays ordinary Wizzy**, as ADR-0028 says. SHA-256 and HMAC-SHA256 come
   first. Their evidence is exact-byte agreement with the published vectors (FIPS 180-4 and
   RFC 6234 for the digest, RFC 4231 for the MAC) and agreement between whole and
   incremental computation, checked in the corpus. They carry no effect, and they make no
   timing promise: fixed-time comparison and zeroing are runtime primitives in
   `std.secrets`, which is where anything the machine must promise lives. A native
   acceleration may later stand behind the same signatures, and when it does it carries a
   disclosed evidence class from G-079, `trusted-native` at best, never silently.
6. **The three records above are amended, not rewritten.** ADR-0028's minting core list
   gains `std.secrets`; ADR-0030's twin rule gains it; ADR-0083's driver gains one request
   for secret bytes when the module lands. Each record carries a dated note pointing here.

## Rejected

- **`std.entropy` with the effect `entropy`.** It names the mechanism the way `fs` and
  `net` do, but the formal core already uses the word for the replayable stream, and a
  reader of a manifest is not asking where the bits come from; they are asking whether the
  program can mint a secret. Python's `secrets` module chose the same purpose naming for
  the same reason: to stop people reaching for the replayable one.
- **Folding the source into `std.crypto` under an effect `crypto`.** One module for all
  security, but ADR-0028 keeps algorithms as ordinary code with no authority of their own,
  and a minting primitive inside that module hides the trust line the manifest exists to
  show.
- **Audited native cryptography in the minting core.** Battle-tested and fast, but it grows
  the trusted computing base and reverses ADR-0028 for a need that exact-byte vectors
  already cover. Decision 5 leaves the door open for a disclosed, never silent, native
  path.
- **Plain bytes plus a comparison function, no holder.** Less compiler work, and the token
  the first service mints would print, trace and `==` in the meantime. The audit already
  had to add trace redaction once; a holder makes the safe path the only path.
- **Documentation only.** The weakest option, and the one F-07 shows does not hold.
- **A `Secret` with an ordinary, fixed-time `==`.** Structural equality is derived and
  never user code; giving one type a different equality would make the operator lie about
  its cost and its meaning. A named function says what it is.

## Interactions

- [spec/13](../spec/13-effects.md) and [design/effects.md](../design/effects.md) name the
  effect as decided and landing at M2; the generated prelude inventory's `std.random`
  paragraph names the source that replaces its promise.
- The formal core's `[P-DRIVER]` gains a secret-bytes request and `[P-HOST]` its mapping
  when the module lands; the word `entropy` there keeps its present meaning.
- G-070 (primitives over randomness) and G-072 (the threat model, which now covers secret
  lifetime, trace files and the `expose` surface); G-080's F-07 gate points here.
- G-049: `bytes` and `expose_bytes` follow `Bytes`.
- [Gate 2](../launch/readiness.md): the preview service's session token comes from
  `std.secrets`.
- The [consumer requirements](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/consumer-foundation-acceptance.md) items
  WC-011 and WZ-020 are answered by this record.
- The [OS userland study](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/os-userland-study-2026-09-04.md) left randomness
  open for the operating system; this record decides the language's side and leaves the
  OS's own source to that project.

## Migration status

Recorded 2026-09-06; nothing is built. ROADMAP row G-134 delivers the module, the holder
and the two algorithms in the M2 outer ring, before `net`. The decision-points row that
held this fork is closed. The inventory text and the two effect pages were updated with
this record.

## Acceptance

- A program that `uses secrets` never renders the clause, the manifest or `wzi
  capabilities` with `random` standing for it, and `wzi capabilities` lists `secrets` as
  minted.
- `scope deterministic` refuses every `std.secrets` operation that carries the effect with
  the same diagnostic family as `random`.
- `{secret}` in a string, `wzi run` output, an effect trace, a diagnostic and a test
  failure message each show `<redacted>`; `==` on a `Secret` is `error[secret-equality]`
  with a fix-it naming `secrets.equal`; a `Secret` as a map key is a type error.
- Under `--seed` both backends observe the same simulated draws; two production runs
  differ; a trace that holds a `secrets` reply is written owner-only and renders redacted.
- `secrets.equal` compares the full length of both operands whatever the first differing
  byte, verified on the primitive on every backend.
- The FIPS 180-4, RFC 6234 and RFC 4231 vectors pass whole and incrementally on every
  backend, and the corpus keeps them.
- The M2 preview service mints and verifies its session token through `std.secrets` and
  nothing else.

## Rationale

The manifest is the product. A reader looks at it to learn what a program can do, and
"replays a dice roll" and "mints a secret" are different answers; a name chosen by purpose
gives that answer at a glance and cannot be confused with the stream the formal core
already calls `entropy`. Keeping algorithms in ordinary Wizzy keeps the compiler proving
their effects and the trusted computing base an afternoon's read, exactly as ADR-0028
argues; moving only the promises a machine can keep, timing and zeroing, into the runtime
keeps every claim honest. The holder exists because the first thing the outer ring will
mint is a token, and a token in a `String` leaks through three doors the language already
holds open on purpose: interpolation, traces and derived equality.

## Revisit if

- The rehearsal corpus shows `expose` at most call sites, which would mean the holder is
  paid for and not used; the fallback is a narrower `Secret` API, not a printable one.
- A backend can prove a timing property for Wizzy-level code, which would let fixed-time
  comparison leave the runtime.
- Wizard's OS answers its randomness question with a design the language side must mirror.
- A consumer needs secret draws inside a deterministic scope, which would reopen decision
  4 rather than weaken it.

**Amended 2026-11-09.** By the owner's decision of 2026-11-09 (M2 plan), five details of the surface above are fixed. `Secret` is `Copy` and `Transfer` and is neither `Data` nor `Json`, so a service's handler closure can capture it and it cannot serialize. `token` is base64url without padding (RFC 4648 section 5). `wrap_bytes(Bytes)`, `bytes(count)` and `expose_bytes` land with `Bytes`, and `expose(secret)` returns `Result<String, Utf8Error>` because a `bytes` secret may not be UTF-8. "Readable by its owner only" on Windows is an owner-only DACL with no inheritance, or an `Unsupported` outcome and never a quiet fallback.

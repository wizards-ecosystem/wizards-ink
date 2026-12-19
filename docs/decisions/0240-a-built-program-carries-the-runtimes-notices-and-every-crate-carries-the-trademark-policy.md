# ADR-0240: A built program carries the runtime's notices, and every crate carries the trademark policy

- Status: accepted
- Date: 2026-12-19
- Amends: [ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md) in three
  statements of fact: what a program that contains the runtime inherits (decision 1), what
  relicensing needs (decision 4), and which decisions meet the licence boxes of
  [readiness](../launch/readiness.md) (Interactions)
- Reaffirms: ADR-0141's decisions themselves: `MIT OR Apache-2.0` on every crate, the trademark as
  the attribution mechanism, a `NOTICE` in every crate, and sign-off under the Developer
  Certificate of Origin with no contributor licence agreement

## Problem

ADR-0141 was accepted on 2026-09-07, when `wzi build` wrote a portable artifact that `wizrun`
executed and no user's file contained Wizzy code. Three of its statements are imprecise, and one is
now false in practice.

- Decision 1 says "`wizrt` has no dependencies, so a program that links it inherits nothing
  further". Since [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)
  `wzi build` links a standalone executable that contains the runtime archive (`wizbin`, `wizexec`,
  `wizir`) and the crates beneath it. Having no third-party dependency removes third-party
  obligations only: a copy of the runtime in an executable is still a copy under
  `MIT OR Apache-2.0`, and the archive now has dependencies.
- Decision 4 says "Relicensing Wizzy later will require every contributor's consent". Under
  permissive inbound terms the project may sublicense and combine contributions. What needs every
  contributor's consent is a relicensing that drops the permissive notices.
- Interactions says decisions 3 and 5 satisfy the readiness boxes for an explicit licence and a
  dependency-licence inventory. Decision 5 was withdrawn on 2026-11-10, and an allowlist was never
  an inventory.

Separately, `NOTICE` ends "see TRADEMARK.md". A release archive carries that file beside `NOTICE`;
a crate tarball carries `NOTICE` without it, so the reference leads nowhere there.

## Program

[THIRD-PARTY.md](../../THIRD-PARTY.md), section "Programs you build", already states the obligation
as it is. `scripts/verify.py`'s `licence_texts` check is the program for the crate tarballs: it
requires each published crate to carry the licence texts as the repository has them.

## Decision

1. **An executable built by `wzi build` contains the runtime, and whoever distributes it ships the
   notices.** The program is its author's and takes no Wizzy licence. Its executable contains
   `wizbin`, `wizexec`, `wizir` and the crates beneath them, all MIT or Apache-2.0, so a
   distributor ships the MIT or Apache-2.0 text and those crates' copyright lines with it. The
   `third-party-notices.txt` of the release that built it has them. This is the position of a
   program built by Rust or Go, whose standard libraries are linked into every binary under their
   own permissive terms. No runtime exception is written.
2. **Relicensing that keeps the permissive notices needs no one's consent; dropping them needs
   every contributor's.** The cost ADR-0141 accepted is that second case.
3. **The licence boxes are met by the licence texts and the generated inventory.** The explicit
   licence is `LICENSE-MIT`, `LICENSE-APACHE` and `NOTICE`. The dependency-licence inventory is
   THIRD-PARTY.md and the `third-party-notices.txt` the release workflow generates with
   `cargo-about` against the accepted list in [about.toml](../../about.toml).
4. **Every published crate carries `TRADEMARK.md` beside `NOTICE`.** The copy is byte-identical to
   the repository's, and `licence_texts` checks it with the other three. `NOTICE` is unchanged.

## Rejected

- **A runtime exception, as LLVM's and GCC's.** It would lift the notice duty from built programs,
  and it is a change of licence, which this record does not make. It stays open to the owner.
- **Put the policy's address in `NOTICE` instead.** `NOTICE` is legal text a redistributor must
  reproduce, so it stays as short and as stable as it can be, and an address ages.
- **Leave ADR-0141's statements and rely on THIRD-PARTY.md.** A record that says a built program
  inherits nothing would contradict the page users read.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries:** none.
- **Tooling:** `licence_texts` gains one file. Twelve crate directories gain a copy of
  `TRADEMARK.md`.
- **Self-hosting:** none.
- **Claims:** the licence page and THIRD-PARTY.md already say what decision 1 says.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No release exists,
so no distributed program is affected.

## Acceptance

`python scripts/verify.py ci --job package` passes with `TRADEMARK.md` in `LICENCE_FILES`.

## Rationale

Rust and Go both link a permissively licensed runtime into every program and state the duty rather
than except it. Stating it keeps the licence unchanged and the public page true. A crate tarball
that names a file it does not contain fails the reader at the one place the trademark reservation
is asserted.

## Revisit if

- The owner chooses a runtime exception.
- A distributor reports that the notice duty blocks a real use.
- Qualified legal review reads any statement here differently.

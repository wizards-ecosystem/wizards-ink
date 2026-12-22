# ADR-0141: The license stays permissive and the name carries the credit

- Status: accepted
- Date: 2026-09-07
- Amended by: the owner's 2026-11-10 withdrawal of decision 5 (see the amendment note below)

## Problem

Wizzy has shipped `MIT OR Apache-2.0` since the first commit and has no trademark policy,
no `NOTICE`, no dependency-license inventory, and no stated contributor provenance beyond
an inbound-equals-outbound sentence in [CONTRIBUTING.md](../../CONTRIBUTING.md). The public
launch gate in [docs/launch/readiness.md](../launch/readiness.md) requires an explicit
license and a dependency-license inventory, and [GOVERNANCE.md](../../GOVERNANCE.md) makes
repository visibility an owner declaration. The owner's stated goal is credit, not revenue.

Three things were undecided, and each has a wrong answer that is expensive to reverse once
the repository is public.

- **What the license is expected to accomplish.** A permissive license requires that a copy
  carry the license text. It does not require anyone to name the project, link to it, or
  credit it in a product. Choosing a license to obtain attribution selects the wrong
  instrument, and the mistake is only visible once someone has already forked.
- **Whether the runtime and the compiler share a license.** `wizrt` code is linked into
  programs users build. Every language with that property has an explicit answer: Swift and
  LLVM added bespoke runtime exceptions to Apache-2.0 to keep attribution obligations out of
  user binaries, and the GCC Runtime Library Exception is what permits proprietary output at
  all. An obligation that reaches a user's binary is an adoption tax on every program ever
  written in the language.
- **What contributors grant.** A relicensing option has to exist before the first outside
  contribution or it does not exist. It is preserved by a contributor license agreement,
  which is also a documented cost in contributors; the 2019 LLVM relicensing was structured
  specifically so that project would never need one again.

## Program

- [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md): public wording
  never outruns retained evidence, and adoption is earned rather than claimed.
- [ADR-0126](0126-stability-is-earned-in-stages.md): compatibility promises are staged, and
  a promise attaches to a named artifact.
- [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md): the compiler and the
  runtime are separately owned boundaries, and only one of them ends up inside user output.
- [GOVERNANCE.md](../../GOVERNANCE.md): the owner declares releases, publication, and
  repository visibility, and this governance model is itself reviewed at 1.0.
- [AGENTS.md](../../AGENTS.md): one mechanism per job, and no inert configuration.

## Decision

1. **Every crate keeps `MIT OR Apache-2.0`.** `wizrt`, `wizrun`, `wizc`, and `wzi` carry one
   license expression. `wizrt` has no dependencies, so a program that links it inherits
   nothing further, and no runtime exception has to be written or explained.

2. **The trademark is the attribution mechanism.** [TRADEMARK.md](../../TRADEMARK.md)
   reserves "Wizzy", "The Wizard's Ink", the `wzi` command name, and the logo; permits
   descriptive and nominative use without asking; and requires a behavior-changing fork to
   ship under its own name. The license governs the code, the policy governs the name, and
   neither is asked to do the other's job.

3. **A `NOTICE` file ships in every crate.** It carries the copyright line, the project
   identification, and the trademark reservation. Under Apache-2.0 section 4(d) a
   redistributor who takes the Apache arm must reproduce it wherever third-party notices
   appear. This binds redistributors of Wizzy; it does not reach a user who merely compiles
   a program, because compiling is not redistribution.

4. **Contributors sign off under the Developer Certificate of Origin.** No contributor
   license agreement. The existing inbound-equals-outbound term stands, and DCO sign-off
   records provenance per commit. Relicensing Wizzy later will require every contributor's
   consent, which is the accepted cost of this decision.

5. **The dependency license set is a checked contract.** `deny.toml`
   declares the permitted license expressions, and CI fails on any dependency outside them.

## Rejected

- **Apache-2.0 only for `wizc` and `wzi`, dual for the runtime.** It buys section 4(d)
  attribution with no MIT arm to escape through, on the two crates nobody links into an
  application, and it matches how the dependency graph already looks: `wizc` links
  `cranelift`, which is `Apache-2.0 WITH LLVM-exception` and has no MIT arm, so a
  distributed `wzi` already carries Apache obligations. Refused because the gain is a
  redistributor's notices file reading one paragraph instead of one line, and the cost is
  two license regimes in one workspace, a permanent explanation for every packager and
  contributor, and a `wizc` that GPLv2 tooling cannot link. The owner is not monetizing, so
  there is no leverage to preserve that would justify the second mechanism.
- **Copyleft on the compiler, permissive on the runtime, in the GCC shape.** Refused because
  the reciprocity it buys is contributions to a compiler that has no outside contributors
  yet, and it is paid for in the adoption the project needs first.
- **Any copyleft touching `wizrt`.** Refused permanently. It would reach into every program
  written in Wizzy, which is the one licensing outcome a language cannot recover from.
- **A contributor license agreement.** Refused because the option it preserves is commercial
  relicensing, which the owner has ruled out, and it is paid for in contributors at the
  moment the project most needs them.
- **Per-file SPDX headers.** Refused: 429 source files, no information beyond the
  workspace-level declaration and the crate manifests, and permanent churn.

## Interactions

- [CONTRIBUTING.md](../../CONTRIBUTING.md) gains the DCO sign-off requirement beside the
  existing license term.
- [README.md](../../README.md)'s license section names the trademark policy, so the first
  reader of the repository learns that the code and the name are governed separately.
- The `package` job in [ci.yml](../../.github/workflows/ci.yml) already verifies that both
  license texts appear in every crate tarball; it gains `NOTICE`.
- [docs/launch/readiness.md](../launch/readiness.md) lists an explicit license and a
  dependency-license inventory as launch gates. Decisions 3 and 5 satisfy them.
- Permission requests route to a public issue, or to the private owner channel in
  [GOVERNANCE.md](../../GOVERNANCE.md). No public address is published, because
  [SECURITY.md](../../SECURITY.md) defers that to the Gate 2 launch record; the trademark
  policy inherits that route rather than inventing a second one.

## Migration status

Nothing to migrate. No crate changes its license expression, no published artifact exists
yet, and no outside contribution predates the DCO requirement.

## Acceptance

- Every crate tarball produced by `cargo package` contains `LICENSE-MIT`, `LICENSE-APACHE`,
  and `NOTICE`, byte-identical to the repository copies.
- `cargo deny check licenses` passes on the current graph, and fails when a dependency
  carries a license expression outside the declared set.
- `TRADEMARK.md` states, without qualification, that a behavior-changing fork ships under
  its own name.
- `CONTRIBUTING.md` requires a `Signed-off-by` line and links the DCO text.

## Rationale

The instrument has to match the goal. The goal is that a person who meets a descendant of
this work can find out it came from here. A permissive license cannot deliver that: it is
satisfied by a license file in a directory nobody opens, and under a dual license every
attribution term in the Apache arm is optional, because the taker can choose MIT instead.
The name can deliver it, because a fork that changes behavior has to introduce itself, and
the only honest introduction available names its origin. That is how Rust, Python, Go, LLVM,
and Swift are each credited, and not one of them relies on a copyright license to do it.

The runtime decides the rest. Swift and LLVM both wrote bespoke exceptions to strip
attribution obligations off compiled binaries, having judged that a language whose output
carries legal conditions is a language people route around. Wizzy reaches the same place
without an exception clause, because `wizrt` has no dependencies and is already dual
permissive. Keeping one license expression across all four crates preserves that with one
mechanism instead of two, and the second mechanism was only ever worth its complexity if
there were commercial leverage to protect.

## Revisit if

- A fork ships under a confusing name and the policy proves unenforceable as written, which
  would mean registration, not a stricter document.
- A dependency the compiler needs arrives under terms the declared license set refuses,
  which is a decision about that dependency and not a reason to widen the set silently.
- The owner's position on monetization changes, which reopens decision 4 before the next
  outside contribution and not after.
- Governance moves to a foundation at 1.0 per [GOVERNANCE.md](../../GOVERNANCE.md), which is
  when mark ownership transfers and this record is superseded rather than amended.

**Amended 2026-11-10.** The owner withdrew decision 5: while Wizzy is unreleased the dependency licence set is not a gated contract, so no `deny.toml` exists and CI runs no licence check.

**Amended 2026-12-19 by [ADR-0240](0240-a-built-program-carries-the-runtimes-notices-and-every-crate-carries-the-trademark-policy.md).** Three statements are corrected: an executable that contains the runtime is a copy under `MIT OR Apache-2.0` and its distributor ships the notices; relicensing needs every contributor's consent only when it drops the permissive notices; the readiness boxes for a licence and an inventory are met by the licence texts and the generated inventory, not by decisions 3 and 5.

**Amended 2026-12-21 (the permission route in Interactions).** No private owner channel exists and no contact address is published. A permission request goes to a public issue, and [SECURITY.md](../../SECURITY.md) no longer defers an address to the Gate 2 record: its private route is GitHub's private vulnerability reporting.

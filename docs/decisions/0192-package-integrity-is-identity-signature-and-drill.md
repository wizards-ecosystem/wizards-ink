# ADR-0192: Package integrity is identity, signature and drill

- Status: accepted
- Date: 2026-11-09
- Extends: [ADR-0128](0128-there-are-two-foreign-boundaries.md) (the evidence class recorded in the lock),
  [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)
- Amended by: the owner's 2026-11-10 decisions (see the amendment note below),
  [ADR-0202](0202-four-records-follow-the-m2-audit.md),
  [ADR-0203](0203-eight-corrections-close-the-m2-audit.md),
  [ADR-0208](0208-two-corrections-close-the-claims-audit.md) (`max_evidence` takes `checked`, not `proved`),
  [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) (the `hashlib` cross-check is retired; see the note of 2026-11-16),
  [ADR-0223](0223-eight-corrections-close-the-security-audit.md) (`max_evidence` reads the sources, not the lock)

## Problem

[ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) ends on a sentence: "Unchanged
permissions never imply benign behavior." Integrity (checksums, signatures, attestations), provenance and
compromise response (yanks, namespace transfer, mirror compromise, typosquatting) are "separate policy under
G-076", and the lock "records the evidence class and exact artifacts of every dependency so a policy can
require source builds or approved provenance". The authority diff cannot see a poisoned release that changes
no effect, and nothing yet says what does.

Provenance claims are not enough on their own. The TanStack npm compromise of 2026-05-11 shipped valid SLSA
L3 provenance from a poisoned workflow, and the project's account was that provenance, OIDC and 2FA "all
worked as advertised and still didn't stop this attack". A signature proves who published, and nothing proves
the publisher did not publish the wrong thing. The honest design records what a lock can verify (identity and
signer) and drills the incidents it cannot prevent.

## Program

A `versions.toml` record and an `owners.toml` that pin one release of a package to one tree and one key, in the
shape `wizzy.registry-v1` ([ADR-0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md))
serves:

```toml
[[version]]
version = "1.4.0"
tree = "sha256:91be...07"
yanked = false
publisher = "ed25519:Zm9v...="
signature = "ed25519:YmFy...="
```

```toml
[[owner]]
publisher = "ed25519:Zm9v...="
since = "1.0.0"
```

```toml
[policy]
require_provenance = "signed"
max_evidence = "component-enforced"
build_from_source = true
```

## Decision

**A release is identified by its tree digest, attested by an Ed25519 detached signature over
`name\0version\0tree` made by a publisher key pinned in `owners.toml`, and answered for by incident drills
that run as tests.** `owners.toml` is itself signed by the registry key that `[registries]` pins in the
consumer (`key = "ed25519:<base64>"`). The signature scheme is decided: Ed25519. The crate that implements it
is an implementation detail conditioned on `cargo deny` passing: it must be a verified MIT zero-dependency
crate inside [ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md)'s license list,
and no contract names one before the license check confirms it; if none passes, the evidence class is
`checksum-only`, no signature field exists and `require_provenance = "signed"` is unsatisfiable. SHA-256 is in-tree
Rust held to the FIPS vectors and cross-checked against Python `hashlib`. Provenance is recorded as
`(registry key, publisher key, index record, tree digest)` and claims no SLSA or OIDC property. The lock holds
the evidence class of every dependency ([ADR-0128](0128-there-are-two-foreign-boundaries.md)). Three policy
keys in the root `[policy]` bound what a graph may contain: `require_provenance = signed | any`,
`max_evidence = proved | component-enforced | trusted-native | opaque-native`, and `build_from_source = true`.
The drills are: **yank** (a yank never introduces; a locked yanked version builds and is reported), **namespace
transfer** (a new publisher key for a name is a fact-5 change and needs an acknowledgment), **mirror
substitution** (a tree whose digest differs from the lock is `artifact-mismatch`), **typosquat** (`wzi publish`
refuses a name at Damerau-Levenshtein distance one or confusable with an existing one; `wzi add` warns),
**malicious update with unchanged authority** (shown as facts 5 and 6 in the diff of
[ADR-0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md) with the sentence
"unchanged permissions never imply benign behavior") and **interrupted publish** (artifacts first, index last,
so the index never names a missing tree).

## Rejected

- **Claiming SLSA or OIDC provenance.** The TanStack case is the failure: valid provenance from a compromised
  workflow. A claim the lock cannot verify would read as a safety verdict, which ADR-0129 refuses to give.
- **A transparency log in M2.** Go's checksum database shows the value of one, and Trail of Bits' 2025-12 note
  that a log entry is not trust shows its limit. A log needs a network service this milestone does not have;
  a directory registry can be a git checkout whose history is its own audit trail.
- **Trust on first use of the registry key.** The key is pinned in the consumer's `[registries]` row, so
  adding a registry is a reviewed change to a file in the repository.
- **Checksum only, always.** A checksum proves the bytes did not change and not who made them, and the
  namespace-transfer drill cannot be expressed without a publisher key.

## Interactions

- Memory: none.
- Effects: none.
- Authority: integrity is a separate question from authority and is displayed beside it
  ([ADR-0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md) facts 5 and 6);
  neither implies the other.
- Concurrency: none.
- Tooling: `wzi publish --registry <dir> [--key]` and `wzi yank` are the producers; `wzi audit --json` prints
  the run identity; the three policy keys are read by the resolver's refusal step.
- Native and component boundaries: `max_evidence` and `build_from_source` are checked against the
  [ADR-0128](0128-there-are-two-foreign-boundaries.md) evidence class of each native artifact in the lock; a
  `trusted-native` artifact is the real case the test needs, which lands with G-077.
- Self-hosting: the toolchain's `wzi_sha256` is in the lock, so a self-hosted toolchain is pinned the same way.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md); nothing migrates
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). The signature field is added to the
closed `versions.toml` schema only if the crate condition holds; at the Foundation Baseline the registry
schema is pinned by its `wizzy.registry-v1` name.

## Acceptance

`crates/wzi/tests/supply_chain.rs` runs the six drills as tests, each with its success and an abnormal exit
(an interrupted publish is killed between the artifact write and the index write). `scripts/tests` pins the
SHA-256 cross-check against `hashlib` and the FIPS vectors. The guide's security section states what the lock
verifies and what it does not. The `max_evidence` and `build_from_source` tests run against a real
`trusted-native` artifact when G-077 lands (B7).

## Rationale

Identity by tree digest is what every other mechanism rests on: the lock, the cache, the diff and the trust
row all name a digest. A pinned publisher key turns "who may publish this name" into a fact the diff can show,
and a signed owner list lets a consumer notice a namespace transfer without trusting the registry's say-so.
Provenance stays a recorded tuple because the record's goal is to say honestly what was checked. Cargo is moving the same direction: crates.io
trusted publishing (2025-07) and Rust RFC 3724 (TUF-style index signing, in progress) bind a release to a
publisher and index (`cited`). The drills are tests because a compromise-response promise that is not
exercised is documentation of intent.

## Revisit if

No crate passes `cargo deny` and projects want signatures anyway, or a hosted registry ships and needs a
transparency log. The first is a record choosing a license exception or an in-tree primitive; the second is a
new transport record, not a change to this identity scheme.

**Amended 2026-11-10.** No licence allow-list gates a dependency any longer (ADR-0141's 2026-11-10
note), so this record's conditions on `cargo deny` passing are void.

**Amended 2026-11-15.** `max_evidence` takes `checked` where this record writes `proved`, and a package file that writes `proved` is refused naming the new word ([ADR-0208](0208-two-corrections-close-the-claims-audit.md)).

**Amended 2026-11-16 by [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md).** The cross-check the Acceptance names was `scripts/test_tree_digest.py`, not a `scripts/tests` directory, which never existed. It was retired on 2026-11-14 in the test cut and no evidence tag holds it, so nothing compares the tree digest with `hashlib` any longer. `fips_180_4_vectors` in `crates/wizc/src/sha256.rs` pins the SHA-256 FIPS vectors.

**Amended 2026-11-21.** `max_evidence` and the other policy keys are checked against facts recomputed from the resolved, verified sources where a lock is made or loaded, not against the evidence class a lock row records; a row that disagrees makes the lock stale ([ADR-0223](0223-eight-corrections-close-the-security-audit.md)).

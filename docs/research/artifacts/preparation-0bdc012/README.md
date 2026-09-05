# Canonical preparation checkpoint, 2026-09-05

The release compiler for this checkpoint has the exact recorded source bytes of
commit `0bdc0120bb1484202d9e76a7c979a6a64cfabc42`. All 1,533 compiler inputs match
their committed Git blobs. The local Rust gate passes 1,485 tests, with zero failures
and three ignored tests. The separate 82-file audit run passes all 390 test blocks on
each backend at a 120-second budget per subprocess. These observations do not close
the remaining Foundation or public-launch gates.

## Exact source and build

[git-input-verification.json](git-input-verification.json) records an independent
post-run comparison of all 1,533 paths, totaling 4,821,641 bytes, with the committed
Git blobs. The path set also equals the complete committed projection of the harness's
compiler-input scope. The original [source map](canonical/git-source-map.json),
[release build](canonical/release-build.json), and [pre-gate map](rust-gate/compiler-inputs-before.json)
agree. Their compiler-input aggregate is
`14c1bf21dc8f1e36a973ca93e7503d2a92a323cabe378001492c6365469f972b`.
The maps preserve their original order and aggregate encoding from the audit harness.

Before the build, three checkout files differed from their committed blobs only in
CRLF line endings. [normalization.json](canonical/normalization.json) and the three
original files beneath `canonical/crates/` retain their exact pre-normalization bytes.
Replacing CRLF with LF reproduces the committed SHA256 of each file. No compiler
semantic change or source overlay is concealed by the canonical identity. The raw
build's Git status still lists those files as modified; byte comparisons, rather than
that status label, establish the source identity. New audit files and documentation
changes were separately uncommitted when the compiler was built.

The retained build uses `cargo build --release -p wzi --locked` with Cargo JSON artifact
reporting. It records Rust 1.97.1, Cargo 1.97.1, `x86_64-pc-windows-gnu`, environment
overrides, command output and the exact executable selected from Cargo's output.
The executable SHA256 is
`2a4db55ed8ca53393c5c31fb423cb2a7c074ec71d13899d7b2a0e29ca8f1a4ea`.
The binary remains external at the path in the build record; no binary is copied into
this archive or Git. This is an attested local build, not a reproducible-build claim.

## Gate and audit observations

[gate.json](rust-gate/gate.json) retains successful `cargo fmt --all`,
`cargo clippy --all-targets --locked -- -D warnings`, and `cargo test --locked`.
The exact [test log](rust-gate/test.log) contains 65 successful result summaries,
independently recounted as 1,485 passed, zero failed and three ignored. The pre-command
compiler map is retained; the gate records a successful post-command stability check.
The later build, audit and independent readback have the same compiler map.

That 1,533-file inventory covers workspace Cargo files, all crate files excluding
`target` directories, optional root build/toolchain files and `.cargo` files. It is
not a whole-workspace or continuous test-time snapshot. Tests can read documentation,
examples or operating-system inputs outside that scope; no missing pre-command
attestation for those inputs is invented here. Cargo.lock records dependency identities,
but this archive does not duplicate external dependency sources or the toolchain.

The source-bound [82-file run](../../../../evals/leetcode/results/preparation-0bdc012-reviewed82-2026-09-05.json)
records canonical formatting, warning-denying checking, and matching VM/tree result
arrays: 390 passing test blocks per backend, no recorded panic or timeout, and stable
source, compiler-input and binary identities. Its SHA256 is
`5224fd856d1cca19309567870b95812cf14ffd00ebaeb82c6f40ebc6e239275f`.
The independent [root readback](readbacks/audit-readback.json) binds that run and the
dated [manifest](../../../../evals/leetcode/results/preparation-0bdc012-manifest.json)
and [reconciliation](../../../../evals/leetcode/results/preparation-0bdc012-reconciliation.md).
The original catalog remains 150 entries: 82 files pass at this checkpoint and 68 are
absent and not run. Existing original-contract gaps and historical failed or timed-out
observations remain visible in the dated evidence. The run establishes no controlled
performance comparison or acceptance for unimplemented catalog entries.

[review-batch11](../../../../evals/leetcode/results/review-batch11-2026-09-05.json)
is the independent static review of the ten new author-batch10 files. The unchanged
[author record](../../../../evals/leetcode/results/author-batch10-2026-09-05.json)
describes their earlier pre-format state. The
[format record](../../../../evals/leetcode/results/batch10-format-2026-09-05/record.json)
and retained originals show seven layout-only changes. Static review, author claims,
formatting and executable verification remain distinct; this archive creates no new
review or pass credit. [references.json](references.json) binds those artifacts, the
finite-domain check script, format patch and ten pre-format sources by path, size and
SHA256 without duplicating them.

The fresh [hosted readback](readbacks/hosted-readback.json) inspects package, security,
Windows CI and site-build jobs for this commit. Each inspected job executed zero steps
and has a billing/spending-limit annotation. The original run and job JSON is retained
beside the readback. Those jobs supply no hosted test or publication evidence; the
local passing gate does not replace the missing hosted observations.

The separate [archive-verifier correction review](readbacks/archive-verifier-correction.json)
records a fix to the earlier tooling archive's inventory checker: only its root
`archive.json` is excluded, so an unlisted nested file with that name is rejected.
That record is independent of the compiler gate. Earlier raw review and gate payloads
remain unchanged; this new archive does not rewrite them.

## Verify this archive

[archive.json](archive.json) inventories every payload, including the verifier and its
tests. Only this archive's root inventory file excludes itself; nested inventories are
ordinary payloads. Missing, modified or unlisted files, duplicate JSON keys, symlinks
and nonlocal paths are rejected. The inventory is an integrity map anchored by its
eventual Git commit or separately retained hash, not a signature.

From the repository root:

```text
py -B docs/research/artifacts/preparation-0bdc012/verify_archive.py
py -B docs/research/artifacts/preparation-0bdc012/verify_archive.py --repository . --binary target/release/wzi.exe
py -B -m unittest discover -s docs/research/artifacts/preparation-0bdc012 -p test_verify_archive.py
```

The first command checks the portable archive and its internal evidence joins. The
second also reads all committed Git blobs, the linked repository artifacts and current
audit/harness sources, and hashes the external binary without executing it. A later
source or binary change can make that optional current-state check fail while the
historical archive remains intact. The tests exercise missing/modified payloads, an
unlisted nested inventory, duplicate/nonlocal entries and missing or changed references.
[provenance.json](provenance.json) identifies every exact raw-copy origin and the
post-run archive assembly boundary. No compiler, candidate or hosted job was executed
by the archive verifier.

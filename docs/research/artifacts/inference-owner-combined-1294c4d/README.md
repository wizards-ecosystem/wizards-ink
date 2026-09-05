# Combined inference ownership evidence, 2026-09-05

This packet retains the combined G-022 integration on base
`1294c4d000eef72a2d086804d766b4f98b5752cb`, with the accepted probe/recovery commit
`d77e508ef8f2fbda79ffa7e744e349696a9b6c5c` and pattern-owner/semantic-repair commit
`056b71c70a6c3a9e16afa5b1300d569c4a00b884`. The 21-path patch and exact source maps
identify the tested composition. The base is not a fabricated combined commit.

The combined local gate passes formatting, all-target Clippy with warnings denied,
and the full Rust suite: **1,503 passed, zero failed, three ignored**, independently
recounted across 65 result groups. Commands and raw logs are retained. The original
record discloses an earlier wrapper ImportError before this packet or any Cargo command
was created; no missing failed-wrapper log or fresh tool-version capture is invented.
The combined logs show the Windows execution paths. Tool versions retained in the
accepted owner archives describe those earlier runs, not a new combined attestation.

## Composition and source identity

The retained [composition review](packet/composition-review.json) found no integration
blocker. Eighteen path results match accepted owner changes, including two deletions.
Only `infer.rs`, `infer/walk.rs` and `infer_tests.rs` required merged contents. Their
exact bytes are retained under `merged/`; the other sixteen resulting source files
remain in the two accepted archives. [source-readback.json](source-readback.json) maps
all 21 paths to merged bytes, accepted source entries or deletions, and binds exact
copies of both accepted archive inventories by their repository path and SHA256.

The pre-gate compiler map covers 1,540 files with aggregate
`d6d0eec12a41e5c3f9e1a9d56c20a90d0a8d7ff27a6f70f77f9ad4b13b6948f6`.
Independent archive-time readback found all current recorded bytes matching. Of those,
1,521 match base Git blobs; the other nineteen and two deletions are exactly the patch.
The narrower 1,440-entry canonical-capture source map agrees with the pre-gate map.

The original gate and capture record successful source-stability checks. Only their
recorded maps and flags are retained: this archive does not manufacture separate
post-command maps, continuous sampling or a whole-workspace attestation. The three
merged files were copied after the gate and capture, and their hashes match both
recorded maps. These compiler inventories do not cover every external dependency,
documentation input or host resource a test might use.

## Canonical comparison

The full combined payload is byte-identical to the independently accepted pattern-final
payload: SHA256 `fa89b344c94daf406d64825bb9c6ea4a4abe0e0bfecd321c6d5bab65b97c6764`,
2,196,349 original bytes. It contains 956 cases, with 1,918 references to 875 distinct
complete module tables. The population is the same 951 committed standalone sources
and five explicit project graphs, including prelude tables and syntax diagnostics.
The retained serializer exhaustively handles every ModuleTables field, BodyInfo with
`param_bounds`, and ClosureInfo, normalizing unordered containers only.

This establishes no additional change from combining the probe/recovery extraction
with the accepted pattern repair. Relative to the original canonical baseline, the
accepted repair preserves 955 cases and adds the reviewed missing-`n` diagnostic in
one existing or-pattern fixture. The earlier capture using noncanonical logical
filenames remains in the accepted archives; it is not substituted for this corrected
population. Finite parity is not a proof over all programs or a performance claim.

The original [capture helper](packet/canonical/capture.py) temporarily installed the
test-only serializer, ran one ignored capture test, and restored the checkout. Its
input, harness, output and source identities are retained. That helper and Rust harness
are inert evidence here; archive verification never executes either. The combined
capture is a separate observation from the 1,503-test full gate.

## Archive integrity and boundaries

[archive.json](archive.json) inventories every stored file except itself. Large packet
files use deterministic gzip with both stored and original path/size/SHA256 records;
decompression reproduces every target-packet byte. Smaller logs, helpers and records
remain plain files. The root inventory is the only exclusion: an unexpected nested
`archive.json`, missing file, changed bytes, duplicate key/path or symlink is rejected.

```text
py -B docs/research/artifacts/inference-owner-combined-1294c4d/verify_archive.py
py -B docs/research/artifacts/inference-owner-combined-1294c4d/verify_archive.py --repository .
```

The first command verifies the portable packet and its evidence joins. The second
also reads the accepted archives' inventories, sixteen source copies and canonical
pattern-final payload. Neither runs compiler, candidate or capture code. No binaries
are included, no earlier archive is rewritten, and the inventory is an integrity map
anchored by a retained hash or eventual commit, not a signed external attestation.

The separate fresh 82-file release run is outside this packet. This local composition
evidence does not close hosted G-020 acceptance, G-023 through G-028, M1, the Foundation
Baseline or any public-launch gate. Current G-022 status is recorded centrally after
integration; the archive supplies the bounded evidence for that statement.

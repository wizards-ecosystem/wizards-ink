# Frozen historical-folder evidence retention

This archive preserves every byte of three frozen disposition packets. It contains
their inventories, provenance, historical helper text and newly retained small raw
records. Their external archive references remain references: no already retained
external payloads or executable binaries are recopied here.

| Frozen packet | Original packet SHA-256 |
| --- | --- |
| ignored | `e8bde8bfa30c039ad768ed5587f64590aed177d36d6822673a2bd61a4b493a0e` |
| owner | `34a52e05d45bc3ae3749b5f414673327441dfdf5060f34b36e3afee417eaa317` |
| oracle | `9b349b963bd846b96e3c3059ba09b42eedb7598732bf77ea3b90ebb0e3b06720` |

The packets were static audits anchored to Git history at
`f5da982e2f6def40273c5d3a704ab78b1b3710b4`. They did not run compiler, guest,
historical sensitivity, benchmark or retained helper code; delete source, files or
refs; or perform publication. Active root/compiler/editor/Salsa/contract work was
outside their scope. This packaging also performs no folder retirement.

The original packet text is intentionally unchanged. In particular, the first
README's heading calls some worktrees "retired", while its actual audit body says
no worktree was changed or removed. That heading is historical wording, not proof
that a folder was retired. Any later retirement requires its own dated record and
the owner's separate reachable-commit/ref and durable-retention checks.

The packet inventories retain 638 ignored-owner paths, 244 further owner paths
plus 3,878 custom build-cache metadata entries, and 630 oracle-folder files. Their
source, stage, line-ending, filename, oracle-population and gate limitations remain
those stated in the original records. Earlier compile/generator/format attempts,
archive-integrity controls, accepted implementations and deliberately inserted
semantic sensitivity variants stay distinct. Old results are never current gates.

The audits found exact external archive matches and named Git reconstructions,
but some joins were pending at their fixed historical anchor. In particular,
`prelaunch-consolidation-7ae3565` was uncommitted at that anchor, including the ten
`codex-v004` overlay copies. Retaining this packet does not retroactively make that
archive committed. Those external bytes and named Git objects must remain
available under the separately reviewed retention/cleanup plan. Local tracking-ref
observations are not new remote checks.

Binary identities and replay limits are retained without binary payloads. Ty's
timing helper lacks an exact build/link/run/output binding. Other timing/benchmark
executables have recorded binary/source/build identities; the standalone symbolic
model lacks its own rustc executable/version attestation. No bit-identical rebuild
is claimed. After binary disposal, exact replay with those old bytes is unavailable;
some historical collectors also name exact executable paths/hashes. Retained
archive integrity and source/log observation readback do not require those bytes.
Ordinary Cargo outputs and the identified temporary Git index are derived products,
not additional accepted evidence. No excluded build directory is certified as a
new exhaustive evidence scan.

`archive.json` is the strict outer inventory. `packets.tar.gz` is deterministic gzip
over a sorted USTAR stream with zero timestamps/ownership and regular files only.
Each tar member retains its original raw bytes. Every frozen root `packet.json`
is preserved, and each inner inventory is checked against its exact member set.
The original helper scripts are inert payloads and are never imported or invoked.

Run `python verify.py` (or `py -3 verify.py` on Windows) from any copied archive
directory. This checks the outer inventory, tar/gzip identities, all packet raw
files, inner inventories, retained gzip payloads, chained packet hashes, and the
1,418 original-to-archive joins against the preserved external-reference metadata.
It requires no old worktree folders and runs no retained code.

Optionally use `python verify.py --repository PATH` to additionally verify the
referenced external archive bytes and recorded source joins. Committed references
are read directly from the fixed historical Git commit; pending references are
read from their explicit repository archive paths and are still labeled pending
at that historical commit. This mode invokes read-only Git commands, never source
or original-layout helpers, and does not access original worktrees, fetch remotes,
change refs, or execute compiler/model/guest code. Without this option, the output
explicitly says external reference bytes were not rechecked: integrity of retained
metadata does not independently prove historical execution claims.

The archive is self-contained for packet preservation. Its external evidence and
Git source references are deliberately not duplicated, so complete external
readback requires the named repository objects/artifacts. Hashes bind the retained
records; they do not make their historical claims independently self-proving.

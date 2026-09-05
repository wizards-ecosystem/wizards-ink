# Salsa migration and atomic editor publication: component evidence

This archive preserves two independently reviewed components based on commit
`7ae3565d3df32b781980f3793d98694a20127b96`. The Salsa component changes ten paths to
migrate from 0.24 to 0.28.2 while retaining owned query returns and caching contracts.
The six-path atomic publication component was tested separately with Salsa 0.24.
Their integration with current main and the combined gate are outside this archive.

| Component | Retained successful checks | Exact scope |
| --- | --- | --- |
| Salsa 0.28.2 | fmt, all-target Clippy, 1,515 passed / 0 failed / 3 ignored; feature Clippy and MSRV default/feature checks | 1,548 compiler inputs; 67 test-result groups |
| Initial atomic publication | fmt, all-target Clippy, 1,523 passed / 0 failed / 3 ignored | 1,552 compiler inputs; default-feature gate only |
| Corrected atomic publication | fresh fmt, default/feature all-target Clippy, focused tests, 1,523 passed / 0 failed / 3 ignored | same 1,552-input population; 67 full-gate result groups |
| Corrected protocol acceptance | one existing ordinary-thread test passes | all 15 lawful LSP/MCP/service reports require the `query.edit` checkpoint |

The two atomic review findings remain visible. AP-01 found that service edits
bypassed the profiling sample in the old delegating entrypoint. The sample now lives
in shared preparation, including no-op and unknown-file paths. Its targeted gate
then exposed AP-02: an attributed example inclusion selected the unrelated CLI edit
module. Two explicit module paths resolved that compile failure. The final independent
comparison confirms only those four file changes from the initial candidate; both new
test files stayed byte-identical. The original successful default gate, the failed
protocol compile attempt, and all subsequent successful records are retained separately.
The earlier initial test compile failure and formatter attempts are also preserved.

Atomic publication keeps authoritative buffers, all affected sessions, source revisions,
anchor membership and selection within one externally atomic operation under exclusive
ownership. Discarded preparation preserves the published assembly while private query
work and spare inputs may remain. The bound of two input identities per unchanged graph
does not establish a byte ceiling. This component does not complete compiler cancellation,
per-input work budgets, full G-024, new platform qualification or stack measurement.

The original PR 6 dependency intent and historical Ubuntu compile failure are retained
as context. The reviewed migration adds the required API adaptations; that historical
failure is not current platform evidence or erased by local success. No PR, branch,
publication or launch action is performed by this archive.

`originals.json` maps **234 logical files** to **130 gzip objects**, keyed by each
original byte sequence's SHA-256. Repeated maps, source snapshots and logs share objects.
The objects occupy 1,125,399 bytes and decode to 3,933,296 unique bytes; the logical
inventory totals 12,654,469 bytes before deduplication. `summary.json` records these
counts and the separately scoped gate totals. Original line endings and patch bytes
are preserved. An independent normalized patch is a separate artifact with its own hash.

The Salsa packet originally retained before-source snapshots, input maps and a patch,
but no postimage copies. Its ten postimages here were copied at archive time and checked
against the existing gate maps and independent review hashes. They are explicitly labeled
later verified copies, with no retroactive test-time capture claim. Atomic source copies
come from each original gate attempt. The original owner tool-version records retain their
capture timing; this archive adds no new toolchain or process attestation. Reviewed upstream
crate identities remain bound through Cargo.lock and the independent review record; crate
caches and binaries are not duplicated here.

Both owner atomic inventories and both independent reviews are retained exactly. The
initial owner inventory is `a3150c995255cff3e534b204cace6b55f338d8fbfabd986630c97d88ec25ad9b`;
the corrected one is `f1aaa1f73b8b3e306299edbf5aa879101671fdfd9adf293d3ff17211c1334b8a`.
The final atomic independent review is
`d3095e3d7abc7d1613758d55cca25346962a4d217062d9f74bd3eb254bbb7adc`.
Recorded absolute original paths describe provenance and are not required by the verifier.

Run the read-only verifier from the repository root:

```text
python docs/research/artifacts/editor-salsa-components-7ae3565/verify_archive.py
python docs/research/artifacts/editor-salsa-components-7ae3565/verify_archive.py --git-root .
```

The first command checks the actual file set, stored and decoded hashes, complete owner
inventories, source/map/log joins, failed-attempt boundaries, gate recounts and the Salsa
patch reconstruction. The optional second command also reads the twelve relevant baseline
blobs from the main-reachable base and reconstructs both atomic candidates in memory. It
needs no isolated branch objects and does not apply a patch or run a compiler. Only the root
`archive.json` excludes its own hash; a nested file with that name is not exempt. The original
capture, build and review scripts are retained as evidence and are not invoked by verification.

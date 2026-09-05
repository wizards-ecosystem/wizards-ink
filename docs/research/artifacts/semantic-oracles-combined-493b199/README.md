# Combined semantic-oracle evidence on preparation base 493b199

The combined local gate passes **1,515 tests, zero failures and three ignored
tests**, across 67 result groups. Its 96 Core observation rows equal the accepted
component capture byte for byte. A separately built release compiler also passes
the unchanged 82-file audit portfolio: **390 blocks per backend at 120 seconds per
subprocess**. These are bounded G-023 observations, not full Core coverage, native
translation validation, comparative G-056 evidence, or a final Foundation candidate.

## Source composition

[composition.json](composition.json) binds committed base
`493b1996913a2d3c964a425b8e915bf53c929bb1` plus the recorded uncommitted overlays.
The [combined map](packet/full-gate/compiler-inputs.json.gz) contains 1,548 compiler
inputs: 1,537 match the base, three existing files change, and eight are added.
Its aggregate is
`29a6bddf096b10c2558919347254958f99f676c18497624b5ef8fa5c950b7b11`.
The full gate retains one compiler map and its recorded before/after stability
assertion, not two separately persisted maps. No new commit identity is invented
for the working tree that was tested.

The component inventories are copied exactly and remain independently anchored:

| Component | Frozen inventory | Scope retained by its owner |
| --- | --- | --- |
| [Scalar](../scalar-oracle-493b199/README.md) | [f77e34dec36e…](components/scalar-archive.json) | Four new files and one CI line; 828 lawful Int vectors, two tests; both the failed first full gate and successful 1,505-test rerun |
| [Core](../core-oracle-493b199/README.md) | [44e5f0c6eaa4…](components/core-archive.json) | Three new test/template files and its isolated Core index; 48 cases, two spellings, 192 executions; one wrong shared-semantics sensitivity observation |
| [Validator](../bytecode-validator-493b199/README.md) | [76c676f41b2f…](components/validator-archive.json) | Five compiler paths and seven tests; structural checks before and after ownership lowering; isolated 1,510-test gate |

The verifier reconstructs all 14 component postimages from these retained patches
and base Git blobs. Eleven belong to the compiler input map; the generator, CI line
and Core index are outside that map. No duplicate compiler source tree is retained.
The only merged component document is represented by
[core-index-composition.patch](core-index-composition.patch): the scalar test is
added to the isolated Core index's `P-PURE` row. The original
[core-import record](packet/core-import.json) contains the component document's
hash; the final composed document has its own hash in `composition.json`.

The [validator import](packet/validator-import.json) explicitly distinguishes the
owner's CRLF `verify/tests.rs` from the root's LF postimage. Decoding the original
component source and replacing CRLF with LF gives exactly the root bytes. The other
four validator postimages match their original owner hashes. The isolated gate is
not retrospectively relabeled as an LF-input gate; the combined gate tests the LF
composition. The Core owner attests its four owned files, not a complete compiler
input map. Each component retains that original evidence boundary.

The [component readback](packet/component-archive-readback.json) records the root's
independent verifier runs and exact comparison with 28 available Core originals and
all 30 validator originals. Four Core first-attempt source snapshots are separately
identified as reconstructions checked against original recorded hashes. They are
not contemporaneous copies of those sources.

## Gate, oracle and portfolio observations

[gate.json](packet/full-gate/gate.json) records fmt, all-target warning-denying
Clippy, then `cargo test --locked`. The exact [test log](packet/full-gate/test.log.gz)
recounts to 1,515/0/3; its SHA256 is
`7aa6163f1794e2fb742ac7445b92f3e000ae13b30596d9e2ea8e4a7aa780469a`.
The subsequent [optional-feature Clippy record](packet/stack-profile-clippy/readback.json)
also passes against the same 1,548 compiler inputs checked before and after. It
establishes feature compilation, not measured stack use or a memory ceiling.

The [Core capture](packet/full-gate/core-observations.json.gz), SHA256
`89bda66fb9658d3e165881166afcb788d318b15cfb15730b4dbe7e1be8d65d29`,
contains 48 distinct cases in operator and conditional spellings. Each row retains
source, inputs, expected typed values and exact tree/VM output. The
[root mathematical readback](packet/core-independent-readback.json) is separate
from execution evidence. Its sensitivity description joins the original component
observation; the combined gate does not claim to rerun that inserted-error experiment.

The fresh [82-file run](../../../../evals/leetcode/results/oracles-combined-reviewed82-2026-09-05.json),
[first readback](../../../../evals/leetcode/results/oracles-combined-readback-2026-09-05.json),
[dated manifest](../../../../evals/leetcode/results/oracles-combined-493b199-manifest.json)
and [reconciliation](../../../../evals/leetcode/results/oracles-combined-493b199-reconciliation.md)
are referenced by exact path, bytes and hash without copying them. The run's compiler
map equals the combined gate map. Its binary hash is
`7f7d42a398bd26b475365295b3613b36e78a22c428d7ebc105ffb19d489c1fbd`;
the executable remains external. Complete/stable flags, all 328 case processes,
ordered raw backend arrays and every current manifest join are checked. The catalog
stays 150: 82 implemented, reviewed and passing; 68 absent and not run. Historical
observations and original-contract omissions remain intact.

The separate [independent audit review](packet/audit-independent-readback.json)
checks all 82 source/review identities, the 328 raw process observations, and all
396 prior plus 82 new observations. Its exact [assertion script](packet/audit-independent-readback.py.gz)
is retained as review evidence. The archive verifier reads that record and binds
its script and artifact identities; it does not rerun the script or require its
original ignored pre-run target files. The original scope review remains stale:
reconciliation refreshed derived ROADMAP/STATUS context hashes without replacing
the original review or promoting its claims.

The release build/tool records belong to that separate audit invocation. Neither
its timings nor full-gate elapsed durations establish controlled performance or a
whole-workspace/continuous test-time attestation. The compiler map omits external
documentation and host inputs that tests may read. The earlier hosted readback in
the scalar component concerns base 493b199 and zero executed hosted steps; no hosted
combined pass is claimed. Final documentation and protected-site gates are outside
this packet unless explicitly retained as separate observations.

## Verify without executing retained sources

[archive.json](archive.json) inventories every stored payload, including these
verification helpers and tests. Only its root inventory file excludes itself.
Stored/decoded hashes, actual file-set equality, duplicate keys, linked/escaped
paths, component identities, gate counts and Core captures are checked.

```text
py -B docs/research/artifacts/semantic-oracles-combined-493b199/verify_archive.py
py -B docs/research/artifacts/semantic-oracles-combined-493b199/verify_archive.py --repository .
py -B -m unittest discover -s docs/research/artifacts/semantic-oracles-combined-493b199 -p test_verify_archive.py
```

The first command verifies portable retained bytes and internal joins. The second
also reads the frozen component patches/inventories, base Git blobs and linked audit
artifacts; it reconstructs postimages in memory, checks the CRLF distinction, and
revalidates the complete 82-file raw result arrays and dated manifest. It does not
depend on current checkout source bytes or execute a compiler, guest program,
oracle, mutation or component verification script. The inventory is an integrity
map anchored by its separately retained hash or eventual commit, not a signature.

# Arrays native execution refresh: 2026-10-11

The unchanged eight array programs and separate LC347 maximum-cardinality supplement
passed a source-bound VM/native refresh: 18 processes, 36 complete rows and 4,296
independently checked result frames. This is tested mixed native/VM execution and guest
ownership evidence, not a native performance certificate. The
[array scorecards](../../evals/leetcode/comparisons/arrays/scorecards.md#refreshed-native-mode-evidence)
own the current and historical counters; their
[JSON](../../evals/leetcode/comparisons/arrays/scorecards.json) retains every phase,
counter, transition, body admission and source/input identity.

## Population and result boundary

The original batch remains 1,073 cases: 1,063 original-domain cases and ten separately
labeled extensions. The additional original-domain LC347 case reaches n=100,000 and
u=k=20,001, with its complete result independently equal to the inclusive
-10,000..10,000 value domain. Each population ran VM and native mode with two wrapper
activations. Input bytes, solver sources and original labels are identical to the
qualified historical populations; the catalog denominator stays 150.

The independent audit consumed 36 metric rows and 4,296 result frames containing
14,058,452 integers. It compared them with already qualified historical Python outputs
for identical inputs, with direct index/pair and top-k checks and triplet normalization.
No guest, observer or reference-language invocation was repeated for the audit or this
documentation closure.

## Native execution and ownership boundary

Every named native-mode body reports `complete_native_support=false`. Native regions
execute with VM fallback; regional entry and a successful answer do not establish
complete native execution of a solver. VM rows retain zero native transitions and null
native support. Every native row has actual nonzero regional entry.

All rows end with `live=0` and `deferred=0`. Pool storage and immortal state remain
separately observed; zero retained live/deferred ownership does not imply an empty pool
or zero host-memory use. Both phases construct a fresh VM and driver on the same
process/thread. `after-one-prior-wrapper` follows one earlier wrapper, not a new warmed
thread or a globally empty pool.

Source analysis, WIR/native compilation and VM/driver construction precede reset.
The interval includes the complete guest wrapper: reading, parsing, constructing
inputs, solver work, formatting/output and guest teardown. Thread runtime event counters
do not measure total host allocator/RSS costs, and cannot be compared as solver-only
bytes to the Python, Go or Rust allocator windows.

The [native iteration record](native-iteration-cost-2026-10-11.md) attributes a local
owning-list materialization defect to native `IterLen` and copying `IterElem` reads.
Mutation/alias, consuming-Move, projected-place fallback and out-of-frame import controls
remain distinct. This broader refresh preserves complete-program results and ownership
on the repaired compiler, but its compiler graph differs from the historical graph.
It does not isolate every runtime change or attribute remaining COW events to individual
operations. Residual native costs remain in the scorecards, including LC347 and its
maximum supplement. Neither general zero-COW behavior nor native asymptotic performance
follows from these finite observations. The native gate in
[ADR-0086](../decisions/0086-native-execution-holds-the-performance-gate.md) and pointwise
optimization boundary in
[ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)
are unchanged.

## Revision and retained evidence

The execution worktree remains clean at original base
`e40e61b0302ffe4bad69782220a623a53dc39639`, with no tracked changes.
The refreshed compiler/runtime graph is
`7dd5a051b962949ee48caba022c6984ae932977dc1e47b8d491f225008596189`,
covering 2,189 exact component bindings. Historical scorecard fields, timings and prior
graph `a3e86e99ee0854c1c5e334a47b97cbbd467c87637d116fc0c04a470cb4b756aa`
remain unchanged. This refresh collected no timing samples and supplies no quiet-host
latency ratio or universal performance ranking.

Evidence is retained under `build/m1-20261010/reports/`:

| Record | SHA-256 | What it binds |
| --- | --- | --- |
| `arrays-native-refresh-v1/report.json` | `d2b39c86b1a2bea7603fe3fab51f76575a45291a4e4035fddb6c445bf6a3e687` | 18 processes, raw streams, 36 rows and frame assessments |
| `arrays-native-refresh-v1/request-binding.json` | `e53509fe565862669606ff79752e3e75ab0a956ddff94172fe08b186ba6858c2` | Exact source/input/tool/compiler identities, populations and preserved controller history |
| `arrays-native-refresh-v1/build-receipt.json` | `a60f5506a43e0517e28f4234eb67f27844d8baa3846a350ea15fd6e708af4c5f` | One observer build and Cargo-discovered binary |
| `arrays-native-refresh-v1/compiler-before.json` | `0204242d167f68c5b217a752232f64b636752eb8a4ac8e19c832be71a492c867` | All 2,189 components; after record is byte-identical |
| `integrator/arrays-native-refresh-independent-audit.json` | `1c05dbf89d016f18106b11ab94940ff2bdeb95cded045c7169faa1550591ec01` | Independent complete raw-stream and result audit |
| `authority-transition/arrays-native-refresh-final-evidence-handoff-independent-review.json` | `2fd07fff60b215bd27922eb6ea6e4e00b73a88f39585a8a421bd2b2af36593bc` | Independent final source, artifact and handoff review |
| `arrays-native-refresh-v1/documentation-handoff.md` | `6824a5937550ddcadb8b9231239f8944e8c1edac34973507006a9aaeb2642fea` | All historical/current counters, transitions and documentation limits |

The observer binary has SHA-256
`dfa2caa6a5cea8381241f6a8720f4a55ae255e0e949c90822c566491c33d8f9d`.
Its unchanged source has SHA-256
`eade2616a88605c63301c06007519a9e69a10e2e2d5f18656d6d7c56fcb233aa`.
The single build preceded the controller environment/type/digest guard corrections;
its original receipt retains the actual guard limitation and unchanged source/tool/
environment applicability. The corrected frozen controller was independently approved
before dispatch. Earlier preparation failures remain failures; no failed population
was retried.

The execution contract has SHA-256
`8e62b1b704564e169a2e88e92be804f3d75df7b7aec93e20b508bd6c77a40704`.
This separate four-path documentation closure starts at
`77e75b627a8e4fa93fdacc7215a0b801c93335a3`, under contract SHA-256
`a19a174469502790afb8e78758aeff723a41356300239f1cac3798d40330e324`.
Documentation and combined integration qualification remain separate from the completed
runtime artifact audit. No law, public API, lane hold, milestone declaration or M1
signoff changes.

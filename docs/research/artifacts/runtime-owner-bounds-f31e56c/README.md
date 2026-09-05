# Runtime ownership repair evidence, 2026-09-05

WZA-008 and WZA-009 are repaired in commit
`1c23e98b3729a5fd8c2f6cec34758ba69c297fe4`. The retained evidence covers isolated
regressions and operation counters, the combined Rust gate, and full original-workload
verification on the release compiler with its recorded CLI source overlay. It does not
declare the broader G-028, G-056 or Foundation gates held.

## Source identities

These are distinct examined trees:

| Evidence | Source identity | Result |
| --- | --- | --- |
| [Original cost investigation](../minstack-cost-4c6a214/report.json) | Clean `4c6a2140964c5502f8a63ffa424dbc64fd76a3cd` | Twelve diagnostic runs isolate generic cleanup scans and tree validation aliases |
| [Isolated repair](isolated/README.md) | Clean baseline `0cd0e95f900394a92a9ee53980b1761e4f083caf`, then the exact 17-file [isolated overlay](provenance.json) | Counter comparison, six focused regressions, and 1,466 passing Rust tests |
| [Combined gate](combined/gate.json) | `f31e56c459b662aff5f837209ac2a5c08fe95c12` plus the runtime repair and two preexisting CLI/scaffold files | 1,475 passing Rust tests |
| [Original LC155 follow-up](../../../../evals/leetcode/results/runtime-owner-lc0155-2026-09-05.json) and [72-file run](../../../../evals/leetcode/results/runtime-owner-reviewed72-2026-09-05.json) | Runtime commit `1c23e98` plus the same two CLI/scaffold files; release executable and all 1,529 compiler inputs attested | LC155 passes both backends; all 72 files pass at 120 seconds per process |

The combined gate ran before the runtime commit was created. Its exact 19-file
[combined overlay](provenance.json) includes `crates/wzi/src/scaffold.rs` and
`crates/wzi/tests/cli.rs`; that gate is not a clean-commit build. The runtime's later
[17-file commit patch](runtime-commit.patch) has parent `f31e56c`; the two CLI files remain
a separate [overlay patch](cli-overlay.patch). The raw source copies preserve line
endings, and the provenance records exact and LF-normalized comparisons with committed
blobs.

The combined source snapshot was captured after the gate and commit. The integrating
agent confirmed no compiler bytes changed during the commit; each captured runtime
source matches its committed blob modulo the recorded CRLF/LF distinction. The original
gate log did not retain a pre-command whole-source digest. The later release-run
attestation does record compiler-input stability. The old isolated `inputs.json`
identifies the `4c6a214` origin of diagnostic workload sources, while
`before-build.json` identifies the actual clean `0cd0e95` baseline binary.

## Repair and verification

Checked bodies retain closed lexical parameter bounds. Interpreter ownership and VM
slot, expression and default-result masks use the shared resource formula with those
bounds. Closures inherit their lexical owner; default arguments use the callee's owner
independently of their frame layout. Unknown parameters and fixed resource leaves
remain conservative. Tree place validation releases its temporary read before immediate
mutation dispatch.

The isolated six regressions cover `Copy`/`Data` closure bounds, callee-owned generic
defaults, unconstrained and fixed resources, linear stack-operation counters, and a real
alias that must still copy. Existing ownership, cancellation, unwind, resource and
backend differential coverage also passes in the full gates.

Independent recounting of raw test summaries confirms:

| Gate | Passed | Failed | Ignored | Result summaries |
| --- | ---: | ---: | ---: | ---: |
| [Isolated](isolated/gate.json) | 1,466 | 0 | 3 | 65 |
| [Combined](combined/gate.json) | 1,475 | 0 | 3 | 65 |

Both gates pass formatting, all-target Clippy with `-D warnings`, and the full Rust test
suite. The isolated [first attempt](isolated/first-gate/gate.json) failed canonical
formatting of a new fixture; its raw output is retained along with the successful rerun.

At 1,000 push/pop pairs, tree retains change from 5,589,516 to 86,016 and VM retains from
5,080,008 to 77,008. Tree list clones change from 1,000 to zero; the VM has zero in both
runs. Patched 2,000/4,000-pair runs fit `86N + 16` tree retains and `77N + 8` VM retains;
live allocations return to zero. These are Windows GNU dev-profile operation counts.
They are not controlled wall-time benchmarks.

The original LC155 file subsequently passes formatting, warning-denying checking, and
all five tests on each backend at the original 120-second process budget. Recorded
test-process elapsed times are 1.030452 seconds for VM and 2.827324 seconds for tree.
The separate 72-file run passes all 351 tests per backend, with no recorded panic or
timeout and stable sources, executable and compiler inputs. Earlier
[600-second LC155 timeouts](../../../../evals/leetcode/results/extended600-lc0155-2026-09-05.json)
remain historical observations. The only LC155 source change is the archived
[verification-header cleanup](../../../../evals/leetcode/results/source-header-cleanup-2026-09-05/transform.json):
every declaration, assertion and workload byte is retained. Concurrent timings support
no direct speedup claim; original-contract gaps elsewhere in the catalog remain separate.

## Archive integrity

[provenance.json](provenance.json) records source maps, aggregate definitions, raw-copy
origins, gate totals and the LC155 release identity. [artifact-hashes.json](artifact-hashes.json)
inventories this archive; [release-compiler-inputs.json](release-compiler-inputs.json)
retains the complete release input hash list. The original isolated README and logs are
copied without edits, so their then-pending integration and LC155 statements describe
that earlier snapshot.

The 55 copied raw text/source/log artifacts and both source overlays retain their exact
bytes. Two large diagnostic executables remain at their original external paths; their
verified hashes and sizes are in `provenance.json`. The copied historical
`isolated/artifact-hashes.json` includes those two external binaries; it is not an
inventory of only locally copied files. No executable binaries are added to Git.

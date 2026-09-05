# Runtime ownership patch evidence

The uncommitted patch at base `0cd0e95f900394a92a9ee53980b1761e4f083caf` preserves closed lexical bounds in checked body metadata and uses the existing resource formula to classify interpreter and VM ownership. Defaults retain their callee's bounds separately from their empty frame layout; closures retain inherited bounds. The tree evaluator completes its validation read before immediate inout dispatch.

The final `fmt` → all-target Clippy with `-D warnings` → full `cargo test --locked` gate passed: **1,466 passed, zero failed, three ignored**, across 65 result summaries. [gate.json](gate.json) contains exact commands and exits. Six focused regressions cover counter scaling, Copy/Data closures, generic defaults, unconstrained and fixed resource cleanup, and aliases. Existing resource, cancellation, panic, termination, VM and native differential tests passed in the full gate.

The first gate stopped on canonical formatting of a new fixture; its logs are preserved in [first-gate](first-gate). The formatter subsequently processed only the five new fixture files, and the complete required gate was rerun. Source bytes have remained frozen since that gate. [source-hashes.json](source-hashes.json) records exact bytes; [source-hashes-normalized.json](source-hashes-normalized.json) records LF-normalized hashes.

The saved clean baseline binary and the patched binary run identical diagnostic sources. Both outputs remain `N checksum 0`, with the checksum and all per-operation assertions verified.

| Backend | N | Retains before | Retains after | COW before | COW after |
|---|---:|---:|---:|---:|---:|
| Tree | 1,000 | 5,589,516 | 86,016 | 1,000 | 0 |
| VM | 1,000 | 5,080,008 | 77,008 | 0 | 0 |
| Tree | 2,000 | — | 172,016 | — | 0 |
| VM | 2,000 | — | 154,008 | — | 0 |
| Tree | 4,000 | — | 344,016 | — | 0 |
| VM | 4,000 | — | 308,008 | — | 0 |

Before counts for the larger sizes remain in the separate 4c6a214 investigation; the clean 0cd0e95 baseline rerun here uses N=1,000. The patched results fit the source-derived linear relations `86N + 16` tree retains and `77N + 8` VM retains. Allocations also grow linearly, and live allocations return to zero. [before-runs.json](before-runs.json), [after-runs.json](after-runs.json), and [summary.json](summary.json) retain exact binary/source identity, commands and counters.

These are diagnostic counter results from a dev-profile Windows GNU build. Raw elapsed fields support no latency claim. The original LC155 audit workload has not been changed or rerun, and its retained timeout status is unchanged pending root integration and original-file verification. This patch does not include the later exclusivity commit and needs the combined integration gate after review.

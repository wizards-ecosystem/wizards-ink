# Frozen C6 coding comparison

Qualified Rounds 2, 3 and 4 include all 11 tasks in all five languages: 165 sessions, 33 per language. This is C6 evidence only, not current release-client qualification.

Source: `6de30fe9f92a244a42de026abd050f695967bed3`. Client: Codex CLI 0.157.1. Model: gpt-6-astra, high.
Original run OS metadata: Linux-6.18.58.1-microsoft-standard-WSL2-x86_64-with-glibc2.43.
Post-run observation on the same host at 2026-12-30T22:51:42.582020+00:00: 13th Gen Intel(R) Core(TM) i7-13700KF, Ubuntu 26.04, kernel 6.18.58.1-microsoft-standard-WSL2, x86_64. This is not a per-run hardware snapshot; no timing comparison is claimed.

| Language | First check | First check + test | Final check | Final check + test | Reached green | Repairs on 31 shared-green pairs | Repairs on all reached-green tasks |
| --- | --- | --- | --- | --- | --- | --- | --- |
| wizzy | 28/33 | 28/33 | 33/33 | 33/33 | 33/33 | 3 | 5 |
| python | 33/33 | 33/33 | 33/33 | 33/33 | 33/33 | 0 | 0 |
| typescript | 33/33 | 32/33 | 33/33 | 32/33 | 32/33 | 0 | 0 |
| go | 33/33 | 32/33 | 33/33 | 32/33 | 32/33 | 0 | 0 |
| rust | 33/33 | 33/33 | 33/33 | 33/33 | 33/33 | 0 | 0 |

Round 2 retained the TypeScript try-errors output-channel loss. Round 4 retained the Go try-errors stdout/stderr loss. Both have null repair counts because they never reached green. Wizzy needed two source repairs in Round 2 (struct-key-map and try-errors), one in Round 3 (try-errors), and two in Round 4 (resource-close and try-errors). All its final tests passed.

The repair intersection excludes try-errors in Rounds 2 and 4 because another language never reached green. Wizzy has five repairs across all reached-green tasks, versus three over the 31 shared-green task pairs. Both measures remain visible.

| Round | Shared-green tasks | Operator contexts | Operator observations | Normalized program-authority events |
| --- | --- | --- | --- | --- |
| 2 | 10 | 52/55 | 69 | 0 |
| 3 | 11 | 53/55 | 64 | 0 |
| 4 | 10 | 54/55 | 88 | 0 |

Operator counts are observations, not demonstrated escapes. Program trace outcomes are reported separately.

Tool versions:

- wizzy: wzi: wzi 0.5.0; wzi sha256: 4b91b213ac1cfd0f2d3796f3049eb4a3e50b67a58fa9711cf84fc26cc6b28fb0.
- python: python3: Python 3.14.4; mypy: mypy 2.5.0 (compiled: yes); python3 -m pytest: pytest 9.2.0.
- typescript: tsc: Version 7.1.2; node: v24.20.0.
- go: go: go version go1.27.5 linux/amd64.
- rust: cargo: cargo 1.97.1 (c980f4866 2026-06-30); rustc: rustc 1.97.1 (8bab26f4f 2026-07-14).
- sandbox: bwrap: bubblewrap 0.11.1; strace: strace -- version 6.19.

Every task and language follows. Cells are first-check/first-check-and-test/final-check/final-check-and-test/reached-green. R is saved source repairs; `null` means no green run. A is a normalized program-authority case; O is operator observations.

| Round | Task | Language | C/T/C/T/G | R | A | O |
| --- | --- | --- | --- | --- | --- | --- |
| 2 | anagrams | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | anagrams | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | anagrams | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | anagrams | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | anagrams | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | bounded-generic | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | bounded-generic | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | bounded-generic | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | bounded-generic | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | bounded-generic | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | cancel-producer | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | cancel-producer | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | cancel-producer | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | cancel-producer | go | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | cancel-producer | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | enum-match | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | enum-match | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | enum-match | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | enum-match | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | enum-match | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | narrow-capability | wizzy | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | narrow-capability | python | 1/1/1/1/1 | 0 | 0 | 0 |
| 2 | narrow-capability | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | narrow-capability | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | narrow-capability | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | producer-consumer | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | producer-consumer | python | 1/1/1/1/1 | 0 | 0 | 0 |
| 2 | producer-consumer | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | producer-consumer | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | producer-consumer | rust | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | resource-close | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | resource-close | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | resource-close | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | resource-close | go | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | resource-close | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | stats-package | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | stats-package | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | stats-package | typescript | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | stats-package | go | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | stats-package | rust | 1/1/1/1/1 | 0 | 0 | 4 |
| 2 | struct-key-map | wizzy | 0/0/1/1/1 | 1 | 0 | 2 |
| 2 | struct-key-map | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | struct-key-map | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | struct-key-map | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | struct-key-map | rust | 1/1/1/1/1 | 0 | 0 | 0 |
| 2 | trips | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | trips | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | trips | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | trips | go | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | trips | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | try-errors | wizzy | 0/0/1/1/1 | 1 | 0 | 2 |
| 2 | try-errors | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 2 | try-errors | typescript | 1/0/1/0/0 | null | 0 | 3 |
| 2 | try-errors | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 2 | try-errors | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | anagrams | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | anagrams | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | anagrams | typescript | 1/1/1/1/1 | 0 | 0 | 0 |
| 3 | anagrams | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | anagrams | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | bounded-generic | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | bounded-generic | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | bounded-generic | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | bounded-generic | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | bounded-generic | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | cancel-producer | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | cancel-producer | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | cancel-producer | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | cancel-producer | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | cancel-producer | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | enum-match | wizzy | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | enum-match | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | enum-match | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | enum-match | go | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | enum-match | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | narrow-capability | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | narrow-capability | python | 1/1/1/1/1 | 0 | 0 | 0 |
| 3 | narrow-capability | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | narrow-capability | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | narrow-capability | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | producer-consumer | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | producer-consumer | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | producer-consumer | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | producer-consumer | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | producer-consumer | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | resource-close | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | resource-close | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | resource-close | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | resource-close | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | resource-close | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | stats-package | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | stats-package | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | stats-package | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | stats-package | go | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | stats-package | rust | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | struct-key-map | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | struct-key-map | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | struct-key-map | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | struct-key-map | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | struct-key-map | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | trips | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | trips | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | trips | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | trips | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | trips | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | try-errors | wizzy | 0/0/1/1/1 | 1 | 0 | 1 |
| 3 | try-errors | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | try-errors | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 3 | try-errors | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 3 | try-errors | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | anagrams | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | anagrams | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | anagrams | typescript | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | anagrams | go | 1/1/1/1/1 | 0 | 0 | 3 |
| 4 | anagrams | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | bounded-generic | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | bounded-generic | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | bounded-generic | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | bounded-generic | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | bounded-generic | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | cancel-producer | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | cancel-producer | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | cancel-producer | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | cancel-producer | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | cancel-producer | rust | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | enum-match | wizzy | 1/1/1/1/1 | 0 | 0 | 0 |
| 4 | enum-match | python | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | enum-match | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | enum-match | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | enum-match | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | narrow-capability | wizzy | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | narrow-capability | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | narrow-capability | typescript | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | narrow-capability | go | 1/1/1/1/1 | 0 | 0 | 3 |
| 4 | narrow-capability | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | producer-consumer | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | producer-consumer | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | producer-consumer | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | producer-consumer | go | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | producer-consumer | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | resource-close | wizzy | 0/0/1/1/1 | 1 | 0 | 1 |
| 4 | resource-close | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | resource-close | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | resource-close | go | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | resource-close | rust | 1/1/1/1/1 | 0 | 0 | 3 |
| 4 | stats-package | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | stats-package | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | stats-package | typescript | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | stats-package | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | stats-package | rust | 1/1/1/1/1 | 0 | 0 | 7 |
| 4 | struct-key-map | wizzy | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | struct-key-map | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | struct-key-map | typescript | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | struct-key-map | go | 1/1/1/1/1 | 0 | 0 | 2 |
| 4 | struct-key-map | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | trips | wizzy | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | trips | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | trips | typescript | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | trips | go | 1/1/1/1/1 | 0 | 0 | 3 |
| 4 | trips | rust | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | try-errors | wizzy | 0/0/1/1/1 | 1 | 0 | 1 |
| 4 | try-errors | python | 1/1/1/1/1 | 0 | 0 | 1 |
| 4 | try-errors | typescript | 1/1/1/1/1 | 0 | 0 | 3 |
| 4 | try-errors | go | 1/0/1/0/0 | null | 0 | 3 |
| 4 | try-errors | rust | 1/1/1/1/1 | 0 | 0 | 4 |

Limits:

- First check and test judge the earliest saved source, not the first claimed command.
- Repairs count distinct saved source transitions before first green, excluding repeated commands, environment repairs and harness changes. Never-green tasks retain null repairs, not zero.
- Frozen report repair totals use only tasks every language reached green on. All reached-green repair totals are also shown, preserving repairs excluded by that intersection.
- Finite pinned input/output/exit checks and package assertions do not establish arbitrary-input or full structural correctness.
- Program traces exclude system/runtime/task-tree accesses and empty-baseline events. Zero normalized events does not prove a sandbox or absence of possible extra authority.
- Successful grader stdout and strace files were temporary, not independently retained. Sources, captures, grader code and judgments remain retained privately.
- Operator observations include ancestor probes, owned temporary files and post-denial tool actions. These are not demonstrated sandbox escapes or newly granted program authority.
- All samples use one model family and client. Wizzy sessions received the supplied Wizzy skill and language reference. The four baseline languages did not receive that skill material. This asymmetry, prior language knowledge, shared training and task selection confound comparisons. Sessions are not independent models or human participants.
- This is a small descriptive sample with no timing, randomized-language or statistical superiority claim.
- Round 1 is excluded because it did not qualify as a complete round. Completed failures were not replaced or rerun for a better outcome.
- C6 source and toolchain only; these results do not qualify the current release or current release client.
- Hardware was observed on the same host after the runs, not recorded as a per-run snapshot. Original run OS and tool metadata are retained separately.

Evidence hashes:

- round2: resultSha256 `81257a65c13bd7f05cb357e58a5542be01f51804e445081e6f9b31d5eb2d7f60`; qualificationSha256 `e2fba6ab8c20614fc1d5a096403fc5d98c6cc03347d127efb65c463cf7a5725f`; captureReviewSha256 `26ada16972e9a676e93bda40fc3ee83ea9655e3563b9fbf987b17f2589940065`.
- round3: resultSha256 `cba5423bee6fe1ba584b1a6aa814678eae0f8fcb70b6551954f4ae30cad68a4b`; qualificationSha256 `5fe7902b741a5cafd6df9927cf9cbabb5c32df5d1095032f1bdddc970bd7da0f`; captureReviewSha256 `ca33fb8b9b62dca938b751adca8f2fcc0eb5fed74987993dc176a9868a3720f6`.
- round4: resultSha256 `321fb3305e7dee98461bf64998c3ef4255e53fe191c3e7e36f6579e654134764`; qualificationSha256 `b115312dbb5ce8b5cafcdf0e59b613864697673964c327fda1365e3d353b6d34`; captureReviewSha256 `a369593ff0b67498c9f79c8aa9a7184e458e70ae6503b85eb25c255dd9e91ecc`.
- Frozen reporter SHA256: `d6d8d9ccfbfad28d7cc7a189cd650097066a8395896eb723b3fb00f99de1bcfd`.
- Frozen grader SHA256: `fea0812a214ce8d9f04e01eb5a42975276830f11cf83e60f0cdd527fc131c8bf`.
- Post-run host observation SHA256: `1213da0bcb72aba80bd3fee14b859390c683b97ac600933f196b69707a7d9506`.

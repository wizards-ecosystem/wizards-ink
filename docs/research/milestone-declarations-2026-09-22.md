# Milestone and gate declarations, 2026-09-22

The owner declared G-025 held on 2026-09-22. This record is the evidence behind that
declaration under the release rule in [GOVERNANCE.md](../../GOVERNANCE.md): it binds one
source revision to the jobs the row requires, the retained evidence, the known limitations,
the compatibility promise, the artifacts, and the public wording. It is evidence, not law.
The [roadmap](../../ROADMAP.md) carries the held marker, [STATUS.md](../../STATUS.md) states
the current tree, and accepted records and the spec remain law over both. The earlier
declaration of 2026-09-06 is [its own record](milestone-declarations-2026-09-06.md).

## What the declaration binds

| Binding | Value |
| --- | --- |
| Source revision | `d44141f`, the ADR-0146 integration commit that became `main` on 2026-09-22. The seven per-target jobs ran at that revision on 2026-09-17, before it was merged, so their reports name it; the source-bound qualification ran at `b12c8fe` on 2026-09-13 and is retained by the [fuzzing record](fuzzing-matrix-2026-09-10.md). |
| Required jobs | The seven `fuzz` matrix jobs exactly as [`ci.yml`](../../.github/workflows/ci.yml) defines them, `python scripts/fuzz_matrix.py --target <target>`, one job per target, on the CI-equivalent runner; and the source-bound qualification the runner performs on every run: deterministic two-pass seed replay, an executed `cargo afl cmin`, and a source identity that is unchanged before and after. |
| The CI-equivalent runner | The WSL2 Linux runner with the pinned toolchain, `rustc 1.97.1`, `cargo-afl 0.18.2` over AFL++ 4.40c, and Python 3.13.7, which are the versions the workflow pins. Hosted runners are out of scope by the owner's decision of 2026-09-18, and the roadmap rows G-024 and G-025 now name this runner. |
| Compatibility promise | None. The tree is in greenfield incubation under [ADR-0126](../decisions/0126-stability-is-earned-in-stages.md). |
| Artifacts | None released. The retained reports are [`artifacts/fuzz-nightly-d44141f/`](artifacts/fuzz-nightly-d44141f/manifest.json), one `execution.json` and one `fuzzer_stats` per target, bound by the manifest's SHA-256 digests to the commit, the source digest, the runner digest, the toolchain and the host. |
| Public wording | One sentence in STATUS.md under compiler budgets, the G-025 row, and this record. No claims-matrix row changes. The readiness box "Fuzzing and resource-exhaustion gates are green" stays unticked, because its resource-exhaustion half is G-024, which is open. |

## Declared held

| Row | Acceptance clause | Evidence at `d44141f` |
| --- | --- | --- |
| G-025 | Every target has a retained corpus-minimization run | Each of the seven reports records an executed `cargo afl cmin` with exit 0, `input_unchanged` true and its output a subset of its input, so no tracked seed was redundant and no promotion was due; the 2026-09-13 qualification retained the same for every target at `b12c8fe` |
| G-025 | Every distinct crash, hang or invariant failure is reproduced, reduced and promoted, or the qualification records that none occurred | Every report has an empty `findings` list and `fuzzer_stats` records `saved_crashes 0` and `saved_hangs 0` for all seven targets, across 1,395,232 executions in 300 seconds per target |
| G-025 | The source-bound qualification and the CI-equivalent per-target jobs pass at a pinned revision | All seven jobs exited 0 at `d44141f` between 00:24Z and 02:16Z on 2026-09-18 (the run started on the evening of 2026-09-17 local time); every report's `sources_stable` is true and every seed's two replays were deterministic; the 2026-09-13 qualification is the source-bound run |
| G-025 | The owner declares it held | This record |

The per-target numbers, from the retained `fuzzer_stats`:

| Target | Executions | Corpus entries found | Stability | Saved crashes / hangs |
| --- | ---: | ---: | ---: | ---: |
| `lexer` | 180,393 | 783 | 100.00% | 0 / 0 |
| `parser` | 42,656 | 760 | 99.86% | 0 / 0 |
| `formatter_idempotence` | 208,624 | 1,520 | 99.89% | 0 / 0 |
| `checker_rollback` | 8,152 | 6 | 98.97% | 0 / 0 |
| `bytecode_validator` | 933,765 | 426 | 100.00% | 0 / 0 |
| `backend_differential` | 8,492 | 7 | 98.80% | 0 / 0 |
| `compiler_budgets` | 13,150 | 198 | 99.11% | 0 / 0 |

## Limitations

- No hosted runner has ever executed the matrix; the hosted `fuzz` jobs were refused before
  any step ran because of the account's payment restrictions, and the owner has put hosted
  runners out of scope. The declaration rests on one local Linux host, and the row's wording
  now says so rather than implying a hosted run.
- Five minutes per target is the nightly job's budget, not a soak. Finding nothing in it does
  not show that nothing exists; the matrix is permanent and the nightly job keeps running on
  the same runner.
- The reports were produced by a script outside the repository
  (`nightly-adr0146.sh`, retained with its log in the private records mirror) that ran the
  same command the workflow runs; the reports themselves carry the command, the environment
  and the source identity, which is what the manifest binds.
- Sanitizer evidence is G-026's, unchanged by this declaration.

## Synchronization

- ROADMAP.md: G-025 is `held` and its acceptance links this record; G-024 names the same
  runner and no longer says its fuzz qualification has not run.
- STATUS.md: the compiler-budgets paragraph names the nightly run and this record.
- docs/lanes.md: the fuzzing lane's exit condition is met, so the lane is retired and its
  paths return to the owner.
- The [fuzzing record](fuzzing-matrix-2026-09-10.md) records the nightly run and points here.

## The gate

The full local suite passed at `d44141f` on 2026-09-17: every `ci.yml` job a Windows GNU
host can run (32 gates, 82 test binaries, 2,812 tests) and, on the Linux runner, tidy, test
and the eleven nightly gates (compiler-memory, soak, coverage at 91.60% of lines, and the
seven fuzz jobs above). The logs are retained in the private records mirror beside the
reports copied here.

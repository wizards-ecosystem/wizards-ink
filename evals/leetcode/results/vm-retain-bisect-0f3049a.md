<!-- WZAUDIT: bisect of the VM Min Stack retain change for WZA-008. -->

# VM retain bisect between `1c23e98` and `0f3049a`

Commit `cc2b201c6d6c4d90e08ffb03e94fd35eade041af` ("Preserve argument snapshots and
validate borrowed owners") lowered VM Min Stack retains from `77N + 8` to `72N + 6`. Its
parent `ce569211e3e59f8f8b4a1ba70d94197a60ec6bea` measures `77N + 8`; `cc2b201` measures
`72N + 6`. Here N is the number of push/pop pairs in the workload. Every one of the eight
measured commits builds and matches one of the two formulas exactly, so no commit was
skipped. These are Windows GNU dev-profile operation counts, not timings.

## Result at the boundary

VM retains at each workload size, from the `text_bench` counter driver:

| Commit | N = 1,000 | N = 2,000 | N = 4,000 | Formula |
|---|---:|---:|---:|---|
| `ce56921` (parent) | 77,008 | 154,008 | 308,008 | `77N + 8` |
| `cc2b201` | 72,006 | 144,006 | 288,006 | `72N + 6` |

Between these two commits only two VM counters change: `retains` and `releases`, each
`5N + 2` lower. Allocations, reuses, copy-on-write clones, frees, peak and final live
counts are identical, and all tree-walker counters are identical (`86N + 16` retains on
both). The lower count therefore removes matched retain/release pairs; it is not a
change in allocation or cloning. The bisect attributes the change to `cc2b201` as a
whole. That commit snapshots ordinary call arguments and moves the choice of borrowed
direct-call arguments from VM call lowering into the VM ownership pass; this record does
not isolate which part of it accounts for the `5N + 2` pairs.

`1c23e98` itself measures `77N + 8`, reproducing the
[repair evidence](../../../docs/research/artifacts/runtime-owner-bounds-f31e56c/README.md),
and `0f3049a` measures `72N + 6`, reproducing the
[counter rerun](text-bench-0f3049a.md).

## Method

The range `1c23e98..0f3049a` holds 79 commits. Each step's commit was chosen as `git
bisect` chooses it, with `git rev-list --bisect-all <newest 72N + 6 commit> ^<each 77N + 8
commit>`, without checking out a tree. A step counts as `77N + 8` or `72N + 6` only if all
three VM retain counts equal that formula; a build failure, run failure or any other count
would have been skipped, and none occurred.

Each step:

1. Verifies the SHA-256 of `minstack_1000.wzi`, `minstack_2000.wzi` and
   `minstack_4000.wzi` in the retained
   [`4c6a214` counter investigation](../../../docs/research/artifacts/minstack-cost-4c6a214/report.md)
   against the digests its `workloads.json` records. All match at every step.
2. Extracts `git archive <commit>` into a fresh copy under the lane worktree's ignored
   `target/` directory and touches every file.
3. Builds the commit's own `crates/wizc/examples/text_bench.rs` in the dev profile with a
   fresh copy-specific `CARGO_TARGET_DIR`, from the copy's root:

   ```sh
   CARGO_BUILD_JOBS=3 cargo +1.97.1 build -v -p wizc --example text_bench --locked
   ```

   The step is accepted only if the verbose log shows `Compiling wizc` from the copy's own
   path and the `rustc` invocation for the `wizc` library itself.
4. Runs each workload once per backend from the repository root, with absolute paths, and
   requires exit 0, empty stderr and the expected program output:

   ```sh
   text_bench.exe <workload.wzi> <vm|tree>
   ```

5. Re-checks the binary and workload digests, then deletes the copy and its target
   directory.

The toolchain is rustc 1.97.1 (`8bab26f4f`) and cargo 1.97.1 (`c980f4866`) on
`x86_64-pc-windows-gnu`. The only change to the driver in the range is `98ac661`, which
every step after step 0 includes; `1c23e98` builds the earlier driver, whose SHA-256
`8b43e11f...` is the one the `4c6a214` investigation records.

## Steps

| Step | Commit | VM retains (1,000 / 2,000 / 4,000) | Tree retains | Class | Binary SHA-256 |
|---:|---|---|---|---|---|
| 0 | `1c23e98` | 77,008 / 154,008 / 308,008 | 86,016 / 172,016 / 344,016 | `77N + 8` | `3aeec5bd...` |
| 1 | `0f3049a` | 72,006 / 144,006 / 288,006 | 86,016 / 172,016 / 344,016 | `72N + 6` | `2d63ad93...` |
| 2 | `4db65eb` | 77,008 / 154,008 / 308,008 | 86,016 / 172,016 / 344,016 | `77N + 8` | `1d56f7d1...` |
| 3 | `53d4c05` | 72,006 / 144,006 / 288,006 | 86,016 / 172,016 / 344,016 | `72N + 6` | `749dfaa9...` |
| 4 | `0ab9ae4` | 77,008 / 154,008 / 308,008 | 86,016 / 172,016 / 344,016 | `77N + 8` | `3665af7e...` |
| 5 | `5b7304e` | 77,008 / 154,008 / 308,008 | 86,016 / 172,016 / 344,016 | `77N + 8` | `94c0dd0a...` |
| 6 | `ce56921` | 77,008 / 154,008 / 308,008 | 86,016 / 172,016 / 344,016 | `77N + 8` | `22a4fdcc...` |
| 7 | `cc2b201` | 72,006 / 144,006 / 288,006 | 86,016 / 172,016 / 344,016 | `72N + 6` | `938fad59...` |

The [raw record](vm-retain-bisect-0f3049a.json) keeps each step's full commit, archive
digest, driver digest, build command and target directory, build-log digest, provenance
checks, full binary digest, and every run's exact command, exit code, stdout digest and
complete counters object. The build logs and run outputs are retained with the lane's
task records, outside the repository.

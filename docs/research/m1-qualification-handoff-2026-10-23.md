# M1 qualification handoff, 2026-10-23

Resume M1 qualification from here: land the open work, take the quiet measurements, and
draft the first declaration sitting. This is a dated resume point, not a status register:
[STATUS.md](../../STATUS.md) owns current status and the
[roadmap](../../ROADMAP.md#program-map) owns acceptance and dependencies. No row is
declared held by this record.

**Lifecycle: proposal.** The plan below schedules work the owner has already approved; the
declarations themselves remain the owner's.

## State on 2026-10-23

- `main` = `origin/main` = `50edb971`, which passed the merge tier. Since `cdeabfbb` it
  carries the runner fixes (the Miri set skips a test that finalizes Cranelift code, and
  the fuzz matrix gives AFL a fixed 30-second hang limit instead of `30000+`, which AFL
  read as a ceiling with a 1-second hang confirmation), the nightly toolchain pinned to
  `nightly-2026-09-01` in `ci.yml` and `scripts/nightly.py`, the G-055 refusals, the
  G-040 and G-044 test gaps, G-023's native metamorphic coverage of all 720 programs per
  class and the explicit Cranelift verifier, scope leftovers closed in spawn order on
  every exit path, and the one-check prefix witness for G-031.
- Branch `integration` = `2e3d296c` adds the G-056 refresh (130 of 150 catalogue tasks
  qualified, pinned by `crates/wizc/tests/leetcode.rs`). Its merge tier was stopped
  unfinished, with no failure up to that point; rerun it first.
- Branch `lane/borrow` holds the `read` parameter mode, uncommitted in its worktree: the
  mode end to end, the prelude queries that read their receiver, spec chapters 1, 2, 5
  and 12, and the predictability snippet S12. Its commit tier has not completed (a host
  out-of-memory stop while other builds ran). It sits on `lane/study` (`14188c75`, the
  G-030 study materials under `evals/predictability/`), which lands with it.
- Branch `lane/memfix` holds the WZA-010 and WZA-011 fixes, uncommitted in its worktree:
  a push through an indexed or keyed place no longer copies the inner list, and a List
  passed to an unbounded generic no longer costs O(n) per call. Counters drop from about
  1,000 copies per 1,000 operations to none; the suites have not run yet, and the WZA-011
  change relies on the invariant that a linear value is never shared at runtime.
- The laptop runner is testing `8349ef68` (the five nightly jobs, then the Miri job) and
  takes `50edb971` next. The run at `cdeabfbb` passed compiler-memory, asan, soak and
  coverage and failed fuzz and Miri for the two runner reasons fixed above.

## Decisions taken on 2026-10-22 and 2026-10-23

1. The laptop counts as the CI-equivalent Linux runner with the pinned toolchain for
   G-024 and G-025; the sitting records it in one sentence.
2. The nightly channel is pinned by date and moved deliberately in a change of its own.
3. G-024's clause naming the Salsa lifecycle contract is restated as the owner-by-owner
   retirement contract that shipped, in the declaration change.
4. The laptop moves to a GitHub self-hosted Actions runner, so `ci.yml` is the only job
   definition. Until then this PC pushes each candidate to it.
5. G-056 is refreshed and declared at the second sitting, not the first.
6. G-023's metamorphic oracle runs natively on every program; the native-admitted
   fraction is reported (485 of 7,200 runs entirely compiled today).
7. Read-only queries read their receiver: an opt-in third parameter mode spelled `read`,
   user-declarable, lowering to the WIR-M borrow; by-value stays the default. A new
   decision record holds it; its draft text is in the borrow lane's report.
8. WZA-010 and WZA-011 are fixed now, before the second sitting.
9. The CLI reference gains the sentence that only `check` writes diagnostics to stdout.

## Owner actions

- Name the six G-030 readers and when they can sit. Sessions start once G-055 holds; the
  materials are ready in `evals/predictability/`.
- Generate the runner registration token for the laptop's self-hosted runner (repository
  settings, Actions, Runners), or run `gh auth refresh -h github.com -s admin:org` once.
- Read and declare the first sitting's record when it is drafted.
- Say when to push each candidate after its merge tier passes.

## Engineering steps, in order

1. Read the laptop manifests for `8349ef68` and `50edb971`
   (`ssh limb06@192.168.0.172 'cat ~/wzk/cycle.log'`, then copy `~/wzk/out/<rev>*`
   intact). A failure is fixed where it occurred and the fixed revision pushed to the
   laptop.
2. Rerun the merge tier on `integration`; move `main` on a pass.
3. Finish `lane/borrow`: one commit tier on a quiet machine, commit, add the `read` mode's
   decision record to `docs/decisions/` with its links from spec chapters 5 and 12.
4. Finish `lane/memfix`: the unit and integration suites named in its checkpoint, the
   counter, aliasing and abnormal-exit tests as fixtures, the native tier, the
   `docs/design/memory.md` sentences, the LC210 and LC271 reruns, then commit.
5. Merge both, apply the CLI reference sentence, run the merge tier, move `main`, push.
6. With nothing else running on the PC: the Tier A matrix at 100K lines (G-028,
   `benchmarks/scale/README.md`), the `green_fanout` memory re-measure ADR-0163 asks for,
   and the G-031 latency qualification on regular 10K, regular 100K and the self-host
   rehearsal (the development ratios were 1.02, 1.01 and 0.96). `run.ps1` needs `rg` on
   `PATH` and UTF-8 console input without a byte-order mark.
7. Push that candidate to the laptop and let it run the five jobs and Miri.
8. Draft the first sitting with `scripts/declare_rows.py draft` at that candidate: G-023,
   G-024, G-026, G-028, G-046, G-040 to G-045, G-047 to G-055, G-057 and G-058, citing
   both laptop manifests. G-056, G-031 and G-030 wait for the second sitting.
9. Second sitting: G-030 after the reader sessions, G-031 and G-056 at their qualified
   candidate, then the M1 held change.

## Known residuals

- G-055: operands inside a refused `and`, `or`, `not` or `*` are not checked until the
  fix is applied; `and` at the start of a continuation line and `&raw` are not diagnosed.
- G-040: the native panic case raises its panic in VM code reached through a fallback;
  the research record's G-040 row should say cancellation is covered on the VM and the
  native tier, with the tree walker refusing tasks by name.
- G-031: the one-check witness needs a published program without diagnostics; while a
  buffer has errors the two-check path still runs.
- G-056 findings still open: WZA-013 (builtin call overhead), WZA-014 (quadratic `concat`
  reassignment on the tree walker), WZA-015 (`any`, descending ranges, `&=`).
- The seeded test scheduler can keep a busy task ahead of a runnable one for up to 10,000
  events; the predictability determinism test is therefore a soak test.
- The dev profile builds Cranelift and regalloc2 at `opt-level = 3`, which keeps the
  native metamorphic file near 280 seconds in debug.

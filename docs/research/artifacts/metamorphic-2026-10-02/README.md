# Negative controls of the metamorphic relations

This directory holds the negative controls of the five metamorphic relations in
[`tests/metamorphic.rs`](../../../../crates/wizc/tests/metamorphic.rs), described in the
[oracle record](../../semantic-oracles-2026-09-05.md#metamorphic-relations-2026-10-02) and
run on 2026-10-03 at `a7203763039300cd420a2f9a3d5afef4d548756e`. Each control makes one
rewrite deliberately wrong in an isolated copy of that commit and shows that the relation's
unchanged test catches it on generated programs, reporting each catch on a shrunk program.
No production code changes in any control: the wrong code is the test's own rewrite in
`crates/wizc/tests/metamorphic/transform.rs`.

## Results

Each relation's test rewrites 60 programs for each of the 12 seeds of the backend
differential and stops a seed at its first disagreement, which it shrinks. "Seeds caught"
counts the seeds whose programs exposed the wrong rewrite.

| Relation | Wrong rewrite | Seeds caught | What the shrunk reports show |
| --- | --- | --- | --- |
| Rename | The new name is a binding of the same type inside a piece that reads the renamed binding, and the check that the new name is fresh is removed, so the read is captured | 5 of 12 | Four programs that still check and change their output, a read now meeting the inner binding (`<1>` becomes `<4>`, `-2` becomes `2`, and a panic becomes printed output); one that no longer checks (`type-mismatch`) |
| Reorder | Any two neighbouring statements trade places, across a read or across two effects | 12 of 12 | Five programs that no longer check (a statement moved before the binding it reads, `unknown-name`); five whose two prints come out in the other order; two whose panic moved across a print |
| Inline | A `let` whose value may panic is inlined, past an effect | 8 of 12 | Five programs whose panic now comes after output that was never printed before; three whose panic vanished, because the run never evaluates the inlined value's one read |
| Extract | The first binding the run declares and a later statement reads is not written back | 11 of 12 | Every program prints a different value: the binding keeps the placeholder its `var` was declared with (`Tip(3)` becomes `Tip(0)`, `400` becomes `0`) |
| Dead branch | `if true` in place of `if false`, so the branch is taken | 12 of 12 | Nine programs print a line they never printed; three panic while evaluating what the branch prints |

The unchanged phase of every control passed, and every wrong phase failed with exit 101
on the relation's own report, not on a build or setup error.

## Procedure

Each control ran in two phases, the unchanged phase first:

1. Every earlier copy and build directory of any control was deleted, and `git archive` of
   the commit was extracted into a fresh copy under the worktree's `target/controls/`,
   outside the directory it builds into.
2. In the second phase only, the rewrite in `transform.rs` was changed by exact
   replacement, recorded in `manifest.json` as a unified diff.
3. Every file of the copy was touched; the log records the count (6,656).
4. `cargo test -v -p wizc --locked --test metamorphic -- <relation test> --exact` built
   into a target directory of the phase's own and ran the relation's unchanged test. The
   log shows `wizc` compiled from the copy's own path.
5. The sha256 of the test executable was recorded, and the copy and its target directory
   were deleted.

## Files

- `control-<relation>.log`: for each phase, taken from its full log, the header (copy,
  target directory, files touched, the sha256 of `transform.rs`, the command), the lines
  that show `wizc` compiled from the copy, the whole test run, the exit status and the test
  executable's sha256. Each phase names the full log it was taken from and that log's
  sha256.
- `manifest.json`: the commit, the toolchain, and for each control its wrong rewrite as a
  unified diff and, for each phase, the exit status, duration, files touched, the sha256 of
  `transform.rs` and of the test executable, the seeds caught, and the full log's name and
  sha256.

The full logs, unfiltered, are retained with the round's task records in the private
records mirror, in `2026-10-03-round-4/evidence-oracles/stage-2/`, each listed with its
sha256 in `evidence-oracles/MANIFEST.sha256`.

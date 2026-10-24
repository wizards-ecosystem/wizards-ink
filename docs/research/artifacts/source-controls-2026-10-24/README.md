# Source-level negative controls, 2026-10-24

This directory holds two negative controls at the source level of G-023's validation
ladder, described in the
[oracle record](../../semantic-oracles-2026-09-05.md#2026-10-24-current-coverage-and-a-rerun-source-level-control).
Both ran in an isolated copy of `c9ea74f2ab9df44eb5b39c1d9f068210b443e400`, made with
`git archive` and extracted outside the repository, built into the copy's own target
directory with `CARGO_BUILD_JOBS=4` on Windows 11. Each control changes one production
file of the copy by exact replacement; no test, expectation or other pass changed. The
unchanged copy passed each catching test first, and each mutation was reverted and the
file compared byte for byte with the original before the next one.

| Control | Wrong transformation | Command | Unchanged | Mutated |
| --- | --- | --- | --- | --- |
| Wrong token publication | The lexer publishes its `Eof` token starting one byte past the end of the source | `cargo test -p wizc --lib --locked syntax::lexer::metering_tests::eof_and_scalar_token_have_exact_work_and_record_costs` | pass | exit 101: the debug-mode lexer invariant panics with `lossless lexer invariant` at `crates\wizc\src\syntax\lexer.rs:91:5` |
| Live dead branch | Lowering from syntax to the AST turns the condition of an `if false` with no `else` into `true`, a defect every backend shares | `cargo test -p wizc --locked --test metamorphic adding_a_dead_branch_changes_nothing` | pass, 89.54 s | exit 101: all 12 seeds report `DeadBranch changed what a program does` at case 0, each with the original program, its rewrite and every backend's observations |
| Same mutation, backend differential | As above | `cargo test -p wizc --locked --test differential` | not rerun | pass, 9 tests, 2 ignored soaks: the tree walker, the VM and the native tier share the defect, so their differential cannot see it |

The first control reruns the source-level control of the 2026-10-09 isolated-controls
index, whose patch, log and result were not retained; it binds current source. The second
shows what the independent relation adds: in the failing reports the rewritten program
prints or panics the same way on the tree walker, the VM and the native-enabled VM, so only
comparing each backend with itself before and after the rewrite exposes the defect.

## Files

- `wrong-token-publication.patch`, `live-dead-branch-lowering.patch`: each mutation as a
  unified diff against the copy.
- `baseline-lexer.log`, `baseline-dead-branch.log`: the unchanged copy's build and test
  runs, ending in their exit status.
- `wrong-token-publication.log`, `live-dead-branch-lowering.log`,
  `live-dead-branch-differential.log`: the mutated copy's runs, ending in their exit
  status.
- `SHA256SUMS`: the sha256 of every file above.

The copy's absolute path is replaced by `<copy>` in the logs; nothing else is changed.

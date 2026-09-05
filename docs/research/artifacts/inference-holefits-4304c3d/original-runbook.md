# G-022 hole-fit ownership evidence

Base source: `1c23e98b3729a5fd8c2f6cec34758ba69c297fe4`.
The isolated checkout is `wizards-ink-g022-holefits`, branch `codex/g022-holefits`.

`before.jsonl` and `after.jsonl` retain complete JSON responses for `holes`, `fits`,
and `context_for`, plus complete diagnostics. Both use the same `harness.rs` and
self-contained `inputs.json`. `population.json` names the exact committed source paths,
their byte hashes, the generated inputs, and scope limits. `before-source.json` records
the original edited-file hashes; `validation.json` records final source hashes, output
identity, toolchain, and full gate commands/log hashes.

The population is 950 committed embedded programs checked independently with the prelude,
one committed layout fixture, and two generated ranking fixtures. Twenty-four cases have
29 written holes. Four explicit cursor positions produce three answers and one null.
This is query-output parity, not the historical 947-fixture ModuleTables comparison.
It contains no project-graph parity or performance evidence.

`prepare.py` builds the input manifest from this checkout. To reproduce the query pass,
copy `harness.rs` to `crates/wizc/examples/hole_fit_parity.rs`, then run:

```text
cargo run -p wizc --example hole_fit_parity --locked -- target/hole-fit-parity/inputs.json target/hole-fit-parity/reproduced.jsonl
```

Remove only the temporary example afterward. The permanent patch does not add a Cargo
example. `validate.py` compares the retained before/after bytes, runs format, all-target
Clippy and workspace tests in order, retains their complete output, and verifies that the
seven source/test/fixture file hashes stayed fixed throughout. `attempt-1` retains the
first gate, which failed the fixture-organization rule for two inline Wizzy programs;
the final patch stores those programs in classified fixture files. These gates ran on Windows GNU;
other platform gates remain separate.

`attempt-2-2026-09-05-before-prefilter` retains the complete successful first
implementation gate, query output, and all seven source files before review's cost
follow-up. The final API consults the checker-owned name/effect predicate before
type lookup, restoring the previous skip order for rejected candidates. `consider`
reuses that same predicate defensively, so admitted candidates incur a repeated cheap
predicate. This is not a performance-parity claim. `focused.json` binds the final
owner and public-hole integration test logs.

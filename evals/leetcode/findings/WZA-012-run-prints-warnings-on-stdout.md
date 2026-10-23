<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-012: `wzi run`, `wzi build` and `wzi test` printed compiler warnings on stdout

- Severity: P1
- Kind: tooling
- Area: CLI
- Found by: every comparison driver once `redundant-import-alias` made
  `import std.env as env` a warning; the driver's `R` lines arrived after twelve lines of
  rendered warnings and the result-row count no longer matched.
- Law: docs/design/tooling.md: "For `wzi check` the product *is* the diagnostics, so they
  go there. Every other command produces something else ... and writes its diagnostics to
  stderr".
- Status of law: defect.
- Planned: repaired on this branch.

## Repro

```wzi
import std.fs as fs

fn main() uses io {
    print("42")
}
```

`wzi run main.wzi 2>/dev/null` printed the warning block and then `42`.

## Expected

Stdout carries only `42`; the warning goes to stderr.

## Actual

`report` in `crates/wzi/src/main.rs` (used by `run` and `build`) and the human branch of
`crates/wzi/src/testing.rs` wrote the rendered diagnostics with `print!`.

## Impact on the suite

All 78 comparison drivers produced unparseable output until the aliases were removed.

## Repair

Both now write with `eprint!`; `check` keeps stdout. The CLI test
`warnings_go_to_stderr_unless_the_report_is_the_product` in `crates/wzi/tests/cli.rs`
covers `run`, `run --tree-walk`, `test`, `check` and `check --deny-warnings`. The drivers
also drop the redundant alias, so they check warning-free.

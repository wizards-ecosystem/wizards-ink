<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-006: A nested `fn` declaration yields six diagnostics, the first of which leaks the internal `{error}` type, and none says nested functions do not exist

- Severity: P2
- Kind: diagnostic
- Area: parser, checker
- Found by: scratch probe while writing `AUTHORING.md`
- Law: spec/05 declares functions at module level only and never mentions nested declarations; spec/04 "Typed holes" and spec/08 establish that a cascade after one mistake is a defect the language cares about ("one hole never cascades into errors about the code around it").
- Status of law: repaired. spec/05 now says a named function is declared at module
  scope; a nested `fn name(...)` is one `local-named-function`, its signature and body are
  still checked, and later uses of the name are not reported again. No diagnostic renders
  `{error}`. The [resilience tests](../../../crates/wizc/tests/resilience.rs) cover the
  repro and an error inside the refused body. G-023 and G-024 qualification remains open.
- Planned: none.

## Repro

```wzi
fn outer(xs: List<Int>) -> Int {
    fn helper(x: Int) -> Int {
        x * 2
    }
    var s = 0
    for x in xs {
        s += helper(x)
    }
    s
}
```

```text
error[unused-result]: this fn({error}) -> Int value is unused — a discarded value is written `let _ = ...`
error[expected]: expected `(`
error[pattern-type]: this pattern destructures, but the value is _
error[expected]: expected `)`
error[unknown-name]: cannot find `x`
error[unknown-name]: cannot find `helper`
```

## Expected

One diagnostic at the inner `fn`: "functions are declared at module level; move `helper`
out of `outer`" (and, if the language ever intends local functions, a note that it is
not yet available). No diagnostic should render `{error}`.

## Actual

The parser reads `fn helper(x: Int) -> Int { ... }` as an anonymous function expression
followed by junk, then the checker complains about the anonymous function's unused value,
its parameter pattern, and every later use of the name.

## Impact on the suite

Every author coming from Python, JavaScript, Go, Rust, Swift, or Kotlin writes a nested
helper on first attempt in backtracking and DFS problems. The first diagnostic sends them
toward `let _ =`, which is the wrong repair; the leaked `{error}` type suggests the
compiler is confused rather than the program.

## Suggested action

Recognize `fn <name>(` in statement position as a syntax error with a single dedicated
message, and never print a type containing the `{error}` placeholder in a user-facing
diagnostic (render it as `_` or suppress the diagnostic when its subject is already
erroneous, as the hole machinery does). Record in spec/05 that functions are module-level
only, since the current text does not say so.

## Source-bound reconciliation at `0f3049a`, 2026-09-13

Verdict: **reproduced.** The same six diagnostics appear in the same order, and the first
still renders `fn({error}) -> Int`. The only wording change is a colon where the report
shows a dash, from the repository-wide em dash retirement. The integration record
assigns this finding to G-023 and G-024, both open.

The command ran from the repository root at clean base `0f3049a8c149f1836d155b65c61dc30cc08022ca`,
using the release binary built by the [crucible run](../results/crucible-0f3049a.json)
(`target/release/wzi.exe`, SHA-256
`d9dc0b7721979e3c0547c8201b655c04cb1a66827324d85c056d9f84ceedb2ad`), written `wzi` below.

```sh
wzi check evals/leetcode/probes/diag_nested_fn.wzi
```

```text
error[unused-result]: this fn({error}) -> Int value is unused: a discarded value is written `let _ = ...`
 --> evals/leetcode/probes/diag_nested_fn.wzi:4:5
4 |     fn helper(x: Int) -> Int {
  |     ^^^^^^^^^^^^^^^^^^^^^^^^^^

error[expected]: expected `(`
 --> evals/leetcode/probes/diag_nested_fn.wzi:4:8
4 |     fn helper(x: Int) -> Int {
  |        ^^^^^^

error[pattern-type]: this pattern destructures, but the value is _
 --> evals/leetcode/probes/diag_nested_fn.wzi:4:8
4 |     fn helper(x: Int) -> Int {
  |        ^^^^^^^^^^^^^^

error[expected]: expected `)`
 --> evals/leetcode/probes/diag_nested_fn.wzi:4:23
4 |     fn helper(x: Int) -> Int {
  |                       ^^

error[unknown-name]: cannot find `x`
 --> evals/leetcode/probes/diag_nested_fn.wzi:5:9
5 |         x * 2
  |         ^

error[unknown-name]: cannot find `helper`
 --> evals/leetcode/probes/diag_nested_fn.wzi:9:14
9 |         s += helper(x)
  |              ^^^^^^
```

Exit code 1.

<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-006: A nested `fn` declaration yields six diagnostics, the first of which leaks the internal `{error}` type, and none says nested functions do not exist

- Severity: P2
- Kind: diagnostic
- Area: parser, checker
- Found by: scratch probe while writing `AUTHORING.md`
- Law: spec/05 declares functions at module level only and never mentions nested declarations; spec/04 "Typed holes" and spec/08 establish that a cascade after one mistake is a defect the language cares about ("one hole never cascades into errors about the code around it").
- Status of law: gap (the spec is silent on nested `fn`), plus a diagnostic defect (the `{error}` placeholder is not a user-facing type).
- Planned: none found.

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

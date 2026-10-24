<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-005: A lone `{` in a string produces a four-error cascade, and in match-arm position produces no `unparsed-hole` at all

- Severity: P2
- Kind: diagnostic
- Area: parser
- Found by: scratch probe and the repository's own `SYNTAX_STYLE.wzi` line 40
- Law: spec/08 "An unescaped `{` that opens a hole whose contents are not an expression is `error[unparsed-hole]`, reported at the brace with a fix-it that doubles both braces. The lexer has already read the text after the brace as code, so what the parser then finds wrong with it is about a program nobody wrote; those complaints go with the reading, and the one diagnostic that remains names the brace."
- Status of law: repaired. Repro A is one `unparsed-hole`. Repro B is one
  `pattern-string-hole` with the missing `=>`, and the next arm is still read; spec/08
  records the pattern rule. The [resilience tests](../../../crates/wizc/tests/resilience.rs)
  cover both repros. G-023 and G-024 qualification remains open.
- Planned: none.

## Repro A

```wzi
test "brace literal" {
    assert "{" == "{"
}
```

Output (four diagnostics):

```text
error[unparsed-hole]: this `{` opens an interpolation hole, and what follows is not an expression
   = help: write `{{` and `}}` for literal braces
error[unterminated-string]: string literal is never closed
error[expected-expression]: expected an expression
error[expected]: expected a newline to end the statement
```

## Repro B

`SYNTAX_STYLE.wzi` line 40, a match arm whose pattern is a lone-brace string:

```wzi
match character {
    "(" => expected.push(")")
    "{" => expected.push("}")
    _ => { ... }
}
```

Output: three diagnostics, none of them `unparsed-hole`:

```text
error[expected]: expected `=>`
error[expected-expression]: expected an expression
error[expected]: expected a newline or `,` between match arms
```

all at column 37, past the closing `)`. The string `"}" ` on the same line closes the
hole that `"{"` opened, so the lexer never reports the brace and the parser reports a
program nobody wrote, exactly what spec/08 says must not happen.

## Expected

One `unparsed-hole` at the brace with the doubling fix-it, in both cases.

## Actual

Repro A: the promised diagnostic plus three consequential ones. Repro B: no
`unparsed-hole`, and the errors point 20 columns to the right of the mistake.

## Impact on the suite

Bracket-matching problems (Valid Parentheses, Generate Parentheses, decode/encode
strings, JSON-shaped text) all write `"{"` on first attempt. The rule itself is
reasonable; the report is not. Repro B is the one an author cannot decode without already
knowing the rule.

## Suggested action

Make the hole lexer's recovery own the rest of the literal once a hole fails to parse:
after reporting `unparsed-hole`, resynchronize at the next unescaped `"` on the same line
and suppress parser diagnostics inside the recovered span. For repro B, when a hole's
content begins with `"` and the hole is closed on the same source line by a `}` that sits
inside another string literal, prefer the lone-brace reading. Add both repros to the
parser's resilience fixtures.

## Source-bound reconciliation at `0f3049a`, 2026-09-13

Verdict: **reproduced**, and the diagnostic sets have changed since the report. Repro A
now gives five diagnostics instead of four: a `type-mismatch` precedes `unparsed-hole`,
and two `expected` errors follow at the end of the file. Repro B gives four diagnostics,
still none of them `unparsed-hole`. spec/08 still promises the one diagnostic at the
brace, so the status of law is unchanged: defect. The integration record assigns this
finding to G-023 and G-024, both open.

Commands ran from the repository root at clean base `0f3049a8c149f1836d155b65c61dc30cc08022ca`,
using the release binary built by the [crucible run](../results/crucible-0f3049a.json)
(`target/release/wzi.exe`, SHA-256
`d9dc0b7721979e3c0547c8201b655c04cb1a66827324d85c056d9f84ceedb2ad`), written `wzi` below.

```sh
wzi check evals/leetcode/probes/diag_lone_brace.wzi
```

```text
error[type-mismatch]: an `assert` condition has type String, but Bool is required here
 --> evals/leetcode/probes/diag_lone_brace.wzi:4:12
4 |     assert "{" == "{"
  |            ^^^^^^^^^^

error[unparsed-hole]: this `{` opens an interpolation hole, and what follows is not an expression
 --> evals/leetcode/probes/diag_lone_brace.wzi:4:13
4 |     assert "{" == "{"
  |             ^
  = help: write `{{` and `}}` for literal braces

error[unterminated-string]: string literal is never closed
 --> evals/leetcode/probes/diag_lone_brace.wzi:4:22
4 |     assert "{" == "{"
  |                      ^

error[expected]: expected `}` closing the interpolation hole
 --> evals/leetcode/probes/diag_lone_brace.wzi:6:1
6 | 
  | ^

error[expected]: expected `}`
 --> evals/leetcode/probes/diag_lone_brace.wzi:6:1
6 | 
  | ^
```

Exit code 1.

```sh
wzi check evals/leetcode/probes/diag_lone_brace_match_arm.wzi
```

```text
error[non-exhaustive]: this match is missing cases, for example: _
 --> evals/leetcode/probes/diag_lone_brace_match_arm.wzi:4:5
4 |     match c {
  |     ^^^^^^^^^

error[expected]: expected `=>`
 --> evals/leetcode/probes/diag_lone_brace_match_arm.wzi:6:19
6 |         "{" => "}"
  |                   ^

error[unknown-name]: cannot find `_`
 --> evals/leetcode/probes/diag_lone_brace_match_arm.wzi:7:9
7 |         _ => ""
  |         ^

error[expected]: expected a newline or `,` between match arms
 --> evals/leetcode/probes/diag_lone_brace_match_arm.wzi:7:11
7 |         _ => ""
  |           ^^
```

Exit code 1. The errors now fall on the arm lines, but none names the brace at `6:10`,
and the cascade misreports the wildcard arm as an unknown name and the match as
non-exhaustive.

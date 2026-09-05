<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-005: A lone `{` in a string produces a four-error cascade, and in match-arm position produces no `unparsed-hole` at all

- Severity: P2
- Kind: diagnostic
- Area: parser
- Found by: scratch probe and the repository's own `SYNTAX_STYLE.wzi` line 40
- Law: spec/08 "An unescaped `{` that opens a hole whose contents are not an expression is `error[unparsed-hole]`, reported at the brace with a fix-it that doubles both braces. The lexer has already read the text after the brace as code, so what the parser then finds wrong with it is about a program nobody wrote; those complaints go with the reading, and the one diagnostic that remains names the brace."
- Status of law: defect (the spec promises one diagnostic)
- Planned: none found.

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

# Diagnostics and repair

Start with the compiler, not a speculative edit:

```sh
wzi check --format json
wzi fix --check
```

Use human output when explaining an error and structured output when locating or grading a
repair. `wzi explain <diagnostic-code>` supplies the longer compiler-owned explanation.
Do not suppress a warning that can be fixed, because the required gate is
`wzi check --deny-warnings`.

For a typed hole (`???`), request the expected type and ranked fits through the advertised
compiler query schema. Check each candidate against the surrounding effects and ownership
rules before applying it. A type-compatible candidate is not automatically an
authority-compatible one.

`wzi fix` applies only compiler-declared machine-applicable edits. Inspect its diff and
rerun formatting, warning-denied checking, and tests. If no fix is advertised, use the
diagnostic location plus type, member, definition, holes, and ranked-fits queries. Never
guess a request schema; `wzi serve` and `wzi mcp` advertise the accepted names and shapes.

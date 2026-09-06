<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-007: The root `SYNTAX_STYLE.wzi`, the repository's own LeetCode showcase, does not check

- Severity: P2
- Kind: docs
- Area: repository
- Found by: `wzi check` on a copy of `SYNTAX_STYLE.wzi` (copied to `main.wzi` because the uppercase name is not a canonical module name)
- Law: AGENTS.md "Examples are design tests"; CONTRIBUTING.md "A fact with a canonical source in the repository is never restated ... A second copy of a fact does not stay true; it just fails quietly somewhere a reader will find it first."
- Status of law: gap (the file is not in any tested corpus, so nothing binds it)
- Planned: none found.

## Repro

```sh
cp SYNTAX_STYLE.wzi $TMP/syntax_style/main.wzi
wzi check $TMP/syntax_style/main.wzi
```

Seven diagnostics:

- line 40: the `"{"` match arm (WZA-005, repro B);
- line 291: `no in-scope function index_of takes String first`;
- line 292: `no in-scope function to_int takes String first` (the prelude spells it `parse_int` and it returns `Result`);
- lines 376 and 377: `leaf_15` and `leaf_7` are not canonical binding names.

The header says "Does not compile yet — the compiler still implements the language before
them", which was true when the file was written and is now inverted: the compiler is
ahead of the file.

## Expected

The one file at the repository root that shows LeetCode problems in Wizzy compiles, or
says which line is aspirational and why.

## Actual

It is stale in four independent ways, and nothing in CI notices because it is outside
`examples/` and its name is not a loadable module.

## Impact on the suite

This is the document a newcomer opens first to see what Wizzy looks like on familiar
problems. Three of its four failures are the same mistakes this audit's authors made on
their first attempt, which makes it a good measure of how far the language moved from its
sketch. This audit's `problems/` directory now holds working versions of all twelve of
its problems.

## Suggested action

Either move the file under `examples/` with a canonical name and let the corpus tests
bind it, or delete it and point at `evals/leetcode/problems/` or a tested example. Its
header claim should not survive as written.

## Preparation disposition, 2026-09-05

The root sketch is now preserved byte for byte in the
[research archive](../../../docs/research/artifacts/syntax-style-2026-08-31.wzi), with
an indexed [historical-context record](../../../docs/research/archive/syntax-style-archive-2026-09-05.md).
Current launch guidance draws from the specification and gated acceptance examples.
The LeetCode suite remains independently reviewed evaluation material. This closes the
stale root-guidance issue without rewriting the historical evidence or treating all
audit programs as accepted examples. G-008 and G-110 retain the broader teaching and
algorithm coverage gates.

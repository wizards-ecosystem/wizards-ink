# Embedded Wizzy fixtures

Rust tests keep Wizzy source in checked-in files so it can be read, formatted, and
audited as Wizzy rather than as escaped Rust text.

- `programs/` contains complete, parseable sources. They may intentionally have
  semantic errors, but every file is in canonical `wzi fmt` form.
- `projects/` contains multi-file semantic fixtures whose imports and cross-file
  identities are part of the test.
- `layout-inputs/` contains parseable sources whose noncanonical whitespace or line
  breaks are the subject of a formatter or cursor test.
- `syntax-errors/` contains intentionally unparseable sources. Each `.wzi` has a
  sibling `.wzi.diagnostics` file listing the expected lexer and parser diagnostic
  codes in source order.
- `templates/` contains incomplete fragments assembled into programs by their Rust
  tests. They are not independently parsed or formatted.

`../float/` is also a canonical fixture-program root. The `fixtures` integration test
enforces these boundaries, exact syntax-error metadata, fixture references, and the
ban on escaped Wizzy programs in Rust tests.

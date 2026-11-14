# Embedded Wizzy fixtures

The few Rust tests that need Wizzy source keep it in checked-in files so it can be read
and formatted as Wizzy rather than as escaped Rust text. Programs that run or fail on
their own belong in `../../programs/` or `examples/`, where the corpus runner checks them.

- `programs/` contains complete sources read by a single test.
- `layout-inputs/` contains sources whose noncanonical layout is the subject of a test.
- `templates/` contains fragments the generated-program tests assemble.

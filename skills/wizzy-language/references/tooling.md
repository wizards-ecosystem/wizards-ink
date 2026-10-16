# Compiler-owned workflow

`wzi` is the single compiler frontend. Prefer the project-pinned binary when one is
declared; otherwise use `wzi` on `PATH` and record `wzi --version`.

## Required validation

```sh
wzi fmt --check
wzi check --deny-warnings
wzi test
wzi capabilities
```

Run `wzi fmt` only when a formatting edit is intended. Run a program only after reviewing
its capabilities. `--deny-all` narrows the declared whole-program authority; it is not a
general operating-system sandbox.

## Queries

`wzi serve` accepts one JSON request per line. `wzi mcp --root <project>` exposes the same
closed compiler dispatch over local stdio. The server advertises the exact query names and
schemas; inspect those capabilities instead of guessing request shapes. The catalogue
includes diagnostics, type and expected type at a position, symbols, members, definition,
holes, ranked fits, the context of a position, prefix typability, effects, the capability
manifest, formatting, explanation, and SARIF. A `possible` prefix answer carries a suffix
that checks; it shows only that the completed program type-checks, not that it is the
intended change.

If MCP is absent, use the corresponding `wzi` CLI query. A protocol error, compiler
diagnostic, or unsupported query is a fact to report, not permission to invent a result or
bypass the toolchain.

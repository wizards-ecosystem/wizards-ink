---
name: wizzy-language
description: "Use whenever a task creates, edits, reviews, explains, debugs, or migrates Wizzy source (`.wzi`) or a Wizzy project (`wzi.toml`). Also use for Wizzy diagnostics, typed holes, effects, capabilities, formatting, tests, compiler queries, MCP, or LSP setup, even when the request only says to add a function or fix an error. Do not use for unrelated Rust work on the compiler implementation unless the task also requires reasoning about Wizzy language behavior."
metadata:
  short-description: Develop Wizzy with compiler-owned facts
  canonical-site: https://wizzylang.org
  source-repository: https://github.com/wizards-ecosystem/wizards-ink
  release-metadata: references/metadata.json
---

# Wizzy

## Core principles

1. **Resolve the language version before coding.** Run `wzi --version`. Inspect
   `wzi.toml` for a toolchain or language-level pin when those fields exist. Compare the
   result with `references/metadata.json`.
2. **Use compiler-owned facts.** Wizzy is new; training data is not authoritative for its
   syntax or semantics. Diagnostics, advertised query schemas, accepted design decisions,
   and the matching documentation snapshot outrank recollection.
3. **Verify every source change.** Formatting, warning-denied checking, and tests are the
   completion criteria, not optional cleanup.
4. **Never repair code by widening authority.** An added effect or capability is a change
   to the program's security contract, not a convenient fix.

## Documentation selection

Use sources in this order:

1. Compiler diagnostics and the schemas advertised by `wzi serve` or `wzi mcp` for the
   exact program under edit.
2. `https://wizzylang.org/versions/<wzi-semver>/llms.txt` for a released matching
   toolchain. Confirm the language level and source commit in the page metadata.
3. The bundled references below when `references/metadata.json` advertises the same
   toolchain/language level, or when working from the unreleased repository head.

Stop on a version mismatch. Do not silently rewrite a project for a different language
level and do not substitute the unversioned site for a pinned snapshot.

## Reference loading guide

Load only the references relevant to the task:

| Task | Read first | Then consult in the matching docs index |
| --- | --- | --- |
| Write or review ordinary `.wzi` | [language.md](references/language.md) | Tour, specification, standard library |
| Fix a diagnostic or typed hole | [diagnostics-and-repair.md](references/diagnostics-and-repair.md) | Diagnostics and compiler-query reference |
| Change effects, imports, resources, or execution | [authority-and-execution.md](references/authority-and-execution.md) | Effects, capabilities, authority, resources |
| Configure MCP, LSP, CI, or CLI use | [tooling.md](references/tooling.md) | Tooling reference and agent guide |
| Work on old code or a version transition | [compatibility.md](references/compatibility.md) | That version's immutable snapshot |

## Implementation loop

1. Use an existing project pattern or compiler-verified example before inventing a new
   spelling.
2. Make the smallest coherent source change.
3. Ask compiler queries for unknown types, members, definitions, effects, or hole fits.
   Use `wzi mcp --root <project>` when configured and the equivalent CLI command when it
   is not.
4. Run:

   ```sh
   wzi fmt --check
   wzi check --deny-warnings
   wzi test
   ```

5. If format checking fails, run `wzi fmt`, inspect the edit, then repeat all three
   commands. If the same approach fails two or three times, stop repeating it: inspect the
   diagnostic, query the compiler, and load the narrower reference.

Before any execution, follow [authority-and-execution.md](references/authority-and-execution.md).

---
name: wizzy-language
description: "Use whenever a task creates, edits, reviews, explains, debugs, or migrates Wizzy source (`.wzi`) or a Wizzy project (`wzi.toml`), including its diagnostics, typed holes, effects, capabilities, formatting, tests, compiler queries, MCP or LSP. Not for Rust work on the compiler unless it needs Wizzy language behavior."
metadata:
  short-description: Write Wizzy with the compiler's answers
  canonical-site: https://wizzylang.org
  source-repository: https://github.com/wizards-ecosystem/wizards-ink
---

# Wizzy

Wizzy is new: no training data is authoritative for it. The compiler and the
specification outrank anything here.

1. Read [references/language.md](references/language.md), the whole language on one
   page, before writing your first `.wzi`; later, go back to a section through the index
   at its top. It names the toolchain it tracks: if `wzi --version` names another, stop
   and say so rather than rewriting the project for another language level.
2. Write the change.
3. From the project directory, run until the last two pass:

   ```sh
   wzi fmt
   wzi check --deny-warnings
   wzi test
   ```

When a diagnostic is unclear, run `wzi explain <code>`. When an approach fails twice, or
before guessing what a value offers, ask the compiler with `wzi serve` or `wzi mcp`:
[references/tooling.md](references/tooling.md) has the exact requests.

Never fix code by widening authority. A new effect in a `uses` clause or a new `--allow`
flag changes the program's security contract: read `wzi effects` before running a
program, and leave any widening to the user.

---
name: wizzy-language
description: "Use whenever a task creates, edits, reviews, explains, debugs, or migrates Wizzy source (`.wzi`) or a Wizzy project, including its diagnostics, typed holes, effects, capabilities, formatting, tests, compiler queries, MCP or LSP. Not for Rust work on the compiler unless it needs Wizzy language behavior."
metadata:
  short-description: Write Wizzy with the compiler's answers
  canonical-site: https://wizzylang.org
  source-repository: https://github.com/wizards-ecosystem/wizards-ink
---

# Wizzy

Wizzy is new: no training data is authoritative for it. Read
[references/language.md](references/language.md) before writing any `.wzi`; it is the
whole language on one page. Where they differ, the compiler and the specification outrank
it.

The reference opens by naming the toolchain it tracks. Run `wzi --version`; if a release
copy names a different toolchain, stop and say so rather than rewriting the project for
another language level.

After every change, from the project directory:

```sh
wzi fmt
wzi check --deny-warnings
wzi test
```

Repeat until the last two pass. When a diagnostic is unclear, run `wzi explain <code>`;
when an approach fails twice, stop repeating it and query the compiler
([references/tooling.md](references/tooling.md)).

Never fix code by widening authority. A new effect in a `uses` clause or a new `--allow`
flag changes the program's security contract: check `wzi capabilities` before running a
program, and leave any widening to the user.

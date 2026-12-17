---
name: wizzy-language
description: "Write, review, debug or migrate Wizzy source (`.wzi`) and projects (`wzi.toml`). Use for Wizzy syntax, diagnostics, typed holes, effects, capabilities, tests and compiler queries through the CLI, MCP or LSP."
metadata:
  short-description: Write Wizzy with the compiler's answers
  canonical-site: https://wizzylang.org
  source-repository: https://github.com/wizards-ecosystem/wizards-ink
---

# Wizzy

Use the `wzi` toolchain that satisfies `[package].toolchain` and reads `[package].level`
in `wzi.toml`. Inspect the installed version with `wzi --version` and the levels it reads
with `wzi levels`. For a new project, run `wzi new <name>` and work in the new directory.

```wzi
fn count_words(words: List<String>) -> Int {
    words.len()
}

fn main() uses io {
    let count = count_words(["cedar", "moss"])
    print("{count}")
}

test "count words" {
    assert count_words(["cedar", "moss"]) == 2
}
```

Save this as `main.wzi` in an empty directory. `wzi run --allow io main.wzi`
prints `2`; `wzi test --deny-all main.wzi` reports one passing test. The program
gets console access, but its test needs no authority.

- Use `let` for fixed bindings and `var` for assignments. The last expression of a
  block supplies its value. Dot calls put the receiver in the first argument slot.
- Use `{expr}` in strings, `match` for variant payloads, and `try expr` to propagate
  `Err` from a function returning `Result`. Use `??` for a value when an `Option` is `None`.
- Values copy semantically. Mark a mutable parameter `inout` and pass an assignable
  place as `&name` in a plain call. A dot call supplies that receiver place directly.
- A `uses` clause declares authority, such as `io` for the console. Inspect it with
  `wzi effects`. Preserve the program's authority unless the task authorizes a change.

After editing a project, run `wzi fmt`, `wzi check --deny-warnings`, and `wzi test`.
For a loose file, pass its path to each command. Use `wzi explain <code>` for a diagnostic
and `wzi query --help` for compiler questions. Put the cursor after a dot for `members`,
or on `???` for `expectedType`, `fits` and `contextFor`. CLI coordinates come from the
one-based location in the human diagnostic. Use `--brief` with `fits` or `holes` to skip
the full list of names in scope.

Read only the relevant section of [Writing Wizzy](references/language.md) for syntax and
the standard library. [Tooling](references/tooling.md) shows a repair and the serve/MCP
requests. Use `wzi skill show references/language.md` to read the reference without installing.

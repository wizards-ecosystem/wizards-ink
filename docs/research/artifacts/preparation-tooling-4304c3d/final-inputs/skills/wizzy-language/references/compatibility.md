# Bundled compatibility

The repository copy tracks the unreleased source head. There is no previous public Wizzy
language level yet. Release packaging replaces `metadata.json` with the promoted
toolchain version, supported language level, source commit, and immutable documentation
snapshot.

Current source uses `let` for bindings, `var` for mutable bindings, value semantics,
`try` as a prefix, canonical `for`/`while`/`loop`, UFCS, and `{}` interpolation.

Reject legacy or invented forms including string `+`, `++`, postfix `try`, alternate loop
spellings, implicit ambient effects, and mutation that bypasses the language's ownership
and `inout` rules. Confirm finer details in the matching documentation and compiler.

<!-- WZAUDIT: tooling. Coverage of `wzi explain` against every code-shaped string the compiler carries. Generated at wzi 0.0.1, d2e9519. -->

# `wzi explain` coverage

Method: `wzi explain --list --json` gives 116 codes; every one of them has non-empty explanation text.
The diagnostics reference names one code (`missing-effect`), and it is explained.
Below, every string literal shaped like a code (`word-word`) in `crates/wizc/src` outside `explain.rs`, plus the one-word parser code `expected`, that `wzi explain` answers with `explanation: null` and exit 1.
Some strings here may not be diagnostic codes at all; the ones confirmed emitted by `wzi check --json` on a probe are marked.

| Code | `wzi explain <code>` | Confirmed emitted by |
| --- | --- | --- |
| `ambiguous-minus` | exit 1, explanation null |  |
| `authority-free` | exit 1, explanation null |  |
| `cannot-read` | exit 1, explanation null |  |
| `const-cycle` | exit 1, explanation null |  |
| `duplicate-module` | exit 1, explanation null |  |
| `effect-in-type` | exit 1, explanation null |  |
| `effect-polymorphic-value` | exit 1, explanation null |  |
| `escaped-quote-in-hole` | exit 1, explanation null |  |
| `expected` | exit 1, explanation null | diag_if_let.wzi, diag_nested_fn.wzi, diag_tuple_field.wzi |
| `expected-expression` | exit 1, explanation null | diag_if_let.wzi, diag_while_let.wzi |
| `expected-item` | exit 1, explanation null | scratch: stray `}` after an item |
| `expected-pattern` | exit 1, explanation null |  |
| `expected-type` | exit 1, explanation null |  |
| `heap-test-immortal-string` | exit 1, explanation null |  |
| `incomplete-project` | exit 1, explanation null |  |
| `inout-fn-value` | exit 1, explanation null |  |
| `inout-pattern` | exit 1, explanation null |  |
| `inout-through-optional` | exit 1, explanation null |  |
| `int-literal-range` | exit 1, explanation null | scratch: 23-digit literal |
| `invalid-character` | exit 1, explanation null |  |
| `invalid-entry-module` | exit 1, explanation null |  |
| `invalid-escape` | exit 1, explanation null |  |
| `invalid-module-path` | exit 1, explanation null |  |
| `invalid-place` | exit 1, explanation null |  |
| `invalid-rename` | exit 1, explanation null |  |
| `label-in-variant` | exit 1, explanation null |  |
| `labels-required` | exit 1, explanation null |  |
| `linear-element-copy` | exit 1, explanation null |  |
| `linear-element-overwritten` | exit 1, explanation null |  |
| `map-compound` | exit 1, explanation null |  |
| `missing-fields` | exit 1, explanation null |  |
| `missing-import-alias` | exit 1, explanation null |  |
| `module-as-value` | exit 1, explanation null |  |
| `no-path-colons` | exit 1, explanation null |  |
| `no-sources` | exit 1, explanation null |  |
| `no-string-index` | exit 1, explanation null | diag_string_index.wzi |
| `no-string-position-write` | exit 1, explanation null |  |
| `not-renamable` | exit 1, explanation null |  |
| `or-pattern-bindings` | exit 1, explanation null |  |
| `outside-root` | exit 1, explanation null |  |
| `overlapping-renames` | exit 1, explanation null |  |
| `pattern-arity` | exit 1, explanation null | scratch: `(a, b, c)` on a pair |
| `pattern-string-hole` | exit 1, explanation null |  |
| `pattern-type` | exit 1, explanation null |  |
| `positional-after-label` | exit 1, explanation null |  |
| `prefix-spacing` | exit 1, explanation null |  |
| `raw-prefix-touches-quote` | exit 1, explanation null |  |
| `refutable-binder` | exit 1, explanation null |  |
| `rename-collision` | exit 1, explanation null |  |
| `rename-destination-exists` | exit 1, explanation null |  |
| `resource-close-escape` | exit 1, explanation null |  |
| `resource-close-private` | exit 1, explanation null |  |
| `resource-field` | exit 1, explanation null |  |
| `resource-moved-in-guard` | exit 1, explanation null |  |
| `resource-moved-in-loop` | exit 1, explanation null |  |
| `resource-moved-out-of-borrow` | exit 1, explanation null |  |
| `resource-overwritten` | exit 1, explanation null |  |
| `rest-in-variant` | exit 1, explanation null |  |
| `spawn-newline` | exit 1, explanation null |  |
| `stray-brace` | exit 1, explanation null |  |
| `struct-pattern-field` | exit 1, explanation null |  |
| `test-name-hole` | exit 1, explanation null |  |
| `try-operand` | exit 1, explanation null |  |
| `tuple-compound` | exit 1, explanation null |  |
| `type-application-value` | exit 1, explanation null |  |
| `type-arity` | exit 1, explanation null |  |
| `type-as-value` | exit 1, explanation null |  |
| `unexpected-label` | exit 1, explanation null |  |
| `unexpected-ref` | exit 1, explanation null |  |
| `unknown-effect` | exit 1, explanation null |  |
| `unknown-file` | exit 1, explanation null |  |
| `unknown-module` | exit 1, explanation null |  |
| `unknown-trait` | exit 1, explanation null |  |
| `unknown-type` | exit 1, explanation null | scratch: `-> Foo` |
| `unknown-variant` | exit 1, explanation null | scratch: `E.B` on enum without B |
| `unterminated-format-spec` | exit 1, explanation null |  |
| `unterminated-string` | exit 1, explanation null | scratch: `"abc` then newline |
| `utf-8` | exit 1, explanation null |  |
| `variant-arity` | exit 1, explanation null |  |
| `wrong-effects` | exit 1, explanation null |  |

Count: 80 unexplained candidates, 9 confirmed as emitted codes.

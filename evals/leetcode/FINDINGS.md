<!-- WZAUDIT: findings index. One line per finding; details live in findings/. -->

# Findings index

The first seven rows preserve reports made against the historical build. WZA-008 and
WZA-009 retain later counter investigations at clean `4c6a214` and their `1c23e98`
repair, with full original-workload verification at the 120-second process budget.
Each linked record
owns its disposition. WZA-001's cleanup ownership repair is in `a9cf638`, with
focused ownership tests and a clean full Rust gate; the broader execution-budget gate
remains open. WZA-007's stale root guidance is resolved by the indexed, byte-preserving
syntax study archive. The [integration record](../../docs/research/audit-suite-integration-2026-09-05.md)
maps all remaining acceptance work to the existing roadmap.

| ID | Severity | Kind | Title | Found by |
| --- | --- | --- | --- | --- |
| [WZA-001](findings/WZA-001-vm-internal-panic-at-depth-limit.md) | P0 | defect | VM aborts with internal `unreachable` when the depth limit is hit while frames hold heap values; tree walker panics cleanly | `probes/vm_depth_limit_*.wzi` |
| [WZA-002](findings/WZA-002-call-depth-limit-blocks-recursive-solutions.md) | P1 | limitation | Fixed 4,000-frame call-depth limit rules out recursive solutions on LeetCode-sized inputs | `probes/vm_depth_limit_plain.wzi` |
| [WZA-003](findings/WZA-003-inout-exclusivity-rejects-self-referencing-arguments.md) | P2 | limitation | `xs.swap(i, xs.len() - 1)` and `xs.push(xs.len())` rejected by inout exclusivity (ADR-0136 item 1 planned) | `probes/diag_inout_self_read.wzi` |
| [WZA-004](findings/WZA-004-let-bound-closure-cannot-mutate-captures.md) | P2 | gap | A `let`-bound closure that is only called is treated as escaping, so local helpers cannot mutate captured state | `probes/diag_let_bound_closure.wzi` |
| [WZA-005](findings/WZA-005-lone-brace-in-string-cascades.md) | P2 | diagnostic | A lone `{` in a string cascades into four errors, and in match-arm position produces no `unparsed-hole` at all | `probes/diag_lone_brace*.wzi`, historical `SYNTAX_STYLE.wzi` |
| [WZA-006](findings/WZA-006-nested-fn-cascade-leaks-error-type.md) | P2 | diagnostic | Nested `fn` yields six diagnostics, leaks the `{error}` type, and never says nested functions do not exist | `probes/diag_nested_fn.wzi` |
| [WZA-007](findings/WZA-007-syntax-style-file-does-not-compile.md) | P2 | docs | Root `SYNTAX_STYLE.wzi` LeetCode showcase does not check (four stale spellings) | Historical `SYNTAX_STYLE.wzi` |
| [WZA-008](findings/WZA-008-generic-copy-cleanup-cost.md) | P1 | performance | Generic Copy values trigger quadratic resource-cleanup scans | Retained Min Stack counter controls |
| [WZA-009](findings/WZA-009-place-validation-cow-cost.md) | P1 | performance | Tree place-validation temporary forces a clone for each unique-list pop | Retained fill-only and fill/drain controls |

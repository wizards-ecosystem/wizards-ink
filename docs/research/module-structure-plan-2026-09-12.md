# Module structure plan

Lifecycle: proposal. This record plans a behavior-preserving source reorganization. It
does not record a completed split or a passing gate.

## Reassessment

The retirement unification described by the
[adversarial audit](artifacts/adversarial-audit-2026-09-12/05-module-structure.md) landed
before this reassessment and reduced `api/projection.rs`. Its remaining code has one
subject: projecting checked compiler state into public query values. Splitting it again for
line count alone would add module traffic without creating an ownership boundary.

The checkpoint counts below use PowerShell
`(Get-Content -LiteralPath <file>).Count` on the frozen 2026-09-12 source. This counts
physical lines, including blank lines. It reports 3,474 lines for `api/projection.rs`.

Two files still have independent seams worth extracting:

| File | Counted lines | Current shape |
| --- | ---: | --- |
| `crates/wzi/src/lsp.rs` | 8,623 | Production code, inline tests, and test-only helpers still share one file |
| `crates/wizc/src/check/determinism/storage.rs` | 3,874 | A 3,118-line `Workspace` implementation spanning several storage domains |

Packet 05 measured 3,689 lines for `api/projection.rs`, 7,589 for `lsp.rs`, and 2,733 for
`determinism/storage.rs`. On the frozen source, projection is 215 lines smaller, while LSP
is 1,034 lines larger and determinism storage is 1,141 lines larger. The literal packet-05
acceptance that no module grow further was therefore not met. Neither planned structural
split landed in this task.

Moving inline tests out of `lsp.rs` will make the production code easier to review, but
that move does not reduce production coupling and is not the architectural split.

## LSP extraction

The split keeps `run_with_profile` and initialization orchestration in `lsp.rs`. Extract
the rest in this order so every step has one-way dependencies and can pass the complete
existing LSP suite before the next step begins:

1. Move inline tests verbatim to `lsp/tests.rs`.
2. Move request arithmetic, owned-text admission, and retirement helpers to
   `lsp/metering.rs`.
3. Move framing, envelope validation, cancellation, method classification, replies,
   notifications, and error serialization to `lsp/transport.rs`.
4. Move serialized payloads, initialization results, and negotiated client capabilities
   to `lsp/protocol.rs`.
5. Move document and version parsing, file keys, roots, exact URI preservation, and
   percent encoding and decoding to `lsp/identity.rs`.
6. Move hover, definition, completion, code actions, formatting, rename, and all-or-
   nothing workspace-edit translation to `lsp/features.rs`.
7. Move staged document maps, buffer changes, diagnostic preparation, and atomic
   publication to `lsp/documents.rs`.

`metering` and `transport` are leaves. `protocol` and `identity` may depend on
`metering`; `features` may depend on `protocol` and `identity`; `documents` may depend on
`protocol`, `identity`, and `transport`. Only `lsp.rs` coordinates those modules. This
preserves the ownership required by ADR-0099, ADR-0102, and ADR-0109: transport owns
framing and cancellation, identity owns wire spelling, and document publication remains
atomic.

## Determinism storage extraction

Keep carrier and record definitions, `Workspace`, construction, and final retirement in
`storage.rs`. Preserve the existing `canonical.rs` and `trie.rs`, then extract:

- `path.rs`: `text_cmp` through `known_cmp`;
- `value.rs`: `begin_value` through `value_known_entries`;
- `callable.rs`: `callable_unknown` through `callable_target`;
- `environment.rs`: `begin_captures` through `env_merge`;
- `lists.rs`: value lists, callable lists, and return frames;
- `stacks.rs`: site, function, type, and nominal stacks;
- `facts.rs`: formulas, shapes, cleanup, reachability, map entries, and canonical facts.

Each extraction is a standalone structural checkpoint. It changes no accounting constant
or behavior, and it must retain the exact phase-composition, one-unit-short, cancellation,
panic, and full workspace gates before the next extraction begins.

# Module structure plan

Lifecycle: proposal. This record plans two behavior-preserving source reorganizations. The
LSP extraction landed on 2026-09-13 and is recorded under [Landed split](#landed-split).
The determinism storage extraction remains planned; this record claims no completed split
or passing gate for it.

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

### Landed split

The split landed on 2026-09-13 as seven commits on `0f3049a`, one per step above and in
that order. `cargo test -p wzi --locked` passed its 286 tests after every step, and no
assertion, fixture, expectation, or accounting constant changed. Behavior preservation is
`tested` by that unchanged suite, not proven.

Each step moved items verbatim. The only edits are `use` paths, `pub(super)` on the items
and fields that a sibling module or the tests name, test paths that now go through
`super::<module>`, and four `include_str!` fixture paths that gain one `../` because the
tests file sits one directory deeper. `examples/stack_profile.rs` also compiles
`src/lsp.rs` through a `#[path]` attribute, so each child is declared with
`#[path = "lsp/<module>.rs"]`, as `queries.rs` declares its child.

Counted with the same `(Get-Content -LiteralPath <file>).Count` method on the landed
source:

| File | Counted lines | Owns |
| --- | ---: | --- |
| `crates/wzi/src/lsp.rs` | 1,003 | `run_with_profile`, which coordinates the modules, and `prepare_initialize` |
| `crates/wzi/src/lsp/metering.rs` | 113 | Request arithmetic, owned-text admission, retirement walks, and metered JSON field lookup |
| `crates/wzi/src/lsp/transport.rs` | 852 | Framing, envelopes, cancellation, method classification, replies, notifications, and error serialization |
| `crates/wzi/src/lsp/protocol.rs` | 600 | Serialized payloads, the initialization result, and negotiated client capabilities |
| `crates/wzi/src/lsp/identity.rs` | 586 | Document and version parsing, file keys, roots, exact URIs, and percent encoding and decoding |
| `crates/wzi/src/lsp/features.rs` | 787 | Positions, definition, completion, code actions, formatting edits, rename, and workspace-edit translation |
| `crates/wzi/src/lsp/documents.rs` | 588 | Staged document maps, buffer changes, diagnostic preparation, and atomic publication |
| `crates/wzi/src/lsp/tests.rs` | 4,255 | The former inline tests |

Read from each file's `super::` paths, the module references are one-way. `metering` and
`transport` name no sibling. `protocol` and `identity` name only `metering`. `features`
names `protocol`, `identity`, and `metering`. `documents` names `protocol`, `identity`,
`transport`, and `metering`. No module names `crate::lsp`.

Where the steps above leave a placement open, the dependency rule decided it:

- The two metered JSON field lookups are in `metering`, because client capabilities and
  root parsing both call them and `protocol` and `identity` reach only `metering`.
- The window message payloads are in `transport`, whose failure notifications send them.
  The empty diagnostics payload is in `protocol` with the other publication payloads.
- Hover text and completion sort text keep their `Display` impls in `protocol`, beside
  the payloads that serialize them.
- The hover, definition, completion, code action, and formatting request arms stay in
  `run_with_profile`, because they answer through `transport`, which `features` does not
  name. The translation those arms call is what moved.

`run_with_profile` is still 886 lines of request dispatch. The plan keeps it in `lsp.rs`,
and this split does not shorten it.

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

## Test runner ownership 2026 10 09

The CLI test command is `implemented` in `crates/wzi/src/testing.rs`, including
its Clap arguments, selected-test authority checks and output. `main.rs` flattens
those arguments and dispatches to that module. The VM test runner is `implemented`
in `crates/wizc/src/vm/testing.rs`; `vm` re-exports the existing `run_tests` and
`run_tests_with_profile` functions. The extraction changes imports, visibility and
dispatch while preserving the runner bodies.

These boundaries support the three-stream implementation authorized on 2026-10-09.
The [lane registry](../lanes.md) assigns execution and test reporting to G-058,
compiler-state assembly to the spine, and bytecode compilation, validation and
ownership transformations to G-023. Exact task contracts grant prospective files
that existing lane prefixes do not cover. Compiler-origin failure metadata is a
single-writer handoff from compilation to execution reporting.

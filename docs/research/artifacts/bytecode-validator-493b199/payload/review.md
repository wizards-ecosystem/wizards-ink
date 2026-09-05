# G-023 structural bytecode boundary

Base: `493b1996913a2d3c964a425b8e915bf53c929bb1`. Implementation is isolated on
`codex/g023-bytecode-validator`; five source paths are changed. This packet records
local work on Windows GNU. It is not a Foundation, performance, platform, native
translation-equivalence, or complete G-023 acceptance claim.

## Existing pass boundaries at the base

- `fmt/mod.rs:49,83` refuses syntax errors and checks the formatted output's parsed
  shape and comments. `lower.rs:18` produces the arena AST with no independent arena
  validator. The formatter shares its parser with the source path.
- `check/mod.rs` produces the typed AST's World and ModuleTables. That representation
  supplies high-level WIR facts; there is no separate materialized Core/WIR hierarchy.
- `interp/mod.rs:97` binds execution to the exact checked module identities, source,
  ASTs, syntax status, and successful check. It does not validate generated code.
- `vm/compile.rs:46,154` lowers checked input to `vm/code.rs` register bytecode and
  applies `vm/memory.rs:35` ownership transforms to the same Program. The base has only
  local construction assumptions and debug-only parallel-vector assertions at that
  pass, not a whole-Program structural check.
- `native.rs:4247,6767` derives native plans and emits CLIF. `native/preparation.rs`
  independently spells conservative pointwise producer proofs, but uses the same
  bytecode metadata and the native spill plan reuses memory::live_in. Native coverage
  predicates establish admission/coverage, not semantic equivalence.
- Cranelift 0.135.1 already defaults `enable_verifier` to true (codegen-meta
  `shared/settings.rs:71`); JIT `backend.rs:474` calls the context compiler, which
  invokes `verify_if` before and after optimization (`context.rs:141,185,273`). The
  Wizzy native configuration does not disable it. This is CLIF structural validation.
- `artifact.rs:97` invokes `wizrt::Image::new`; `wizrt/src/image.rs:329,377,511` already
  validates the narrower portable representation's budgets, canonical pools/body
  order, operand bounds, strict in-body branches, arity, initialization and types.
  Those portable restrictions cannot simply be imposed on internal VM bytecode.

Baseline source hashes are retained in `baseline-audit-inputs.json`; these references
use the unmodified base's line numbers. The pinned Cranelift source was inspected
locally; no external runtime, deployment, or malformed-program probe was performed.

## Implemented contract

`vm/verify.rs` now runs immediately before and after memory::optimize, returning the
existing ExecutionError type's new InvalidBytecode variant with body/instruction
context. It does not change instructions, metadata, allocation decisions, or guest
semantics. The exhaustive Op match requires an explicit decision for every opcode.

- Body/parameter/register representation and metadata lengths; scalar/span/resource
  per-instruction alignment; mask indices and bounded mask widths; cell slots.
- Body/function/test/constant/closure maps, closure site agreement in both directions,
  the empty writeback sentinel, and referenced Program-owned pools.
- Explicit register operands, local roots, local capture sources, cleanup slots,
  path register operands, and complete checked-add operand windows.
- Branch targets at or before the body end; map pair counts use checked multiplication.
- Direct named calls supply the target's full parameter count; CallDefault supplies
  zero parameters; writeback parameter offsets fit the supplied argument window.
- The ownership pass's separate unwind vector aligns with bodies and all its register
  indices fit their frame. No correctness of the cleanup plan itself is inferred.

## Consumer-derived exceptions and limits

- Empty windows can start at registers (`exec.rs:1871,1876,1886,2063`). Map windows have
  twice the pair count. Branch target code.len() is the existing internal end sentinel
  (`memory.rs:399`), unlike portable Image's strict branch rule.
- Resource masks intentionally trim trailing false bits (`compile.rs:443` at the
  base); their width may be less than the frame width (`code.rs:439` reads missing
  bits as false). Metadata shape does not establish the truth of a resource/scalar bit.
- Named calls materialize defaults into the full resolved parameter window before
  Op::Call (`compile/calls.rs:265-312`). CallDefault enters a no-argument frame
  (`exec.rs:2044`). Builtin, function-value, and nominal constructor arity remain
  outside this slice; no unsupported partial-call rule is introduced.
- Writeback roots and paths refer to the caller; `param` addresses the callee's
  parameter window (`exec.rs:2441,3104`). TupleWrite's source path contains only
  constant Field projections (`exec.rs:2925`); aggregate field bounds remain typed facts.
- Capture-source Local variants reference this frame (`exec.rs:2673`); Capture variants
  and Root::Capture address runtime environments whose size is not stored in Body.
  Capture arity/shared-cell representation, nominal world IDs/field shape, definite
  initialization, scope balancing, ownership truth, and semantic/native equivalence
  are not established here. Unreferenced pool entries have no inferred frame context.
- Validation traverses pooled paths/captures/cleanup plans in each use's body context;
  its cost has not been measured. No performance claim is made.

## Acceptance and retained evidence

Seven new unit tests cover accepted compact masks/end windows, harmless metadata
refusals without executing the altered bytecode, unwind-side-input consistency,
existing classified default/generic/closure/inout/resource fixtures, an existing task
and loop fixture, and the internal error message. Existing VM, memory, resource,
concurrency, and portable-artifact suites cover ordinary compilation and execution
through both new pass checks. The full Rust gate includes the unchanged integration
and differential population; it is not an independent semantic oracle.

`focused.json` retains the first compile attempt's two Rust author errors (missing
explicit helper lifetime and incorrect ClosureId construction); both were repaired.
`focused-v2.json` is the first six-test pass. `focused-final.json` includes seven tests
and selected integrations before the raw task snippet was replaced with an already
classified fixture. The final frozen sources are the ones in `source-identity.json`
and the full gate's maps, including that fixture-only test correction. `full.json`
records actual final tool identities, exit codes, raw log hashes, and input stability.
The maps contain all 3,139 tracked repository files plus the two new verifier files;
target artifacts are excluded. They are broader than only compiler source inputs.

`reviewed.patch` was produced through a separate ignored temporary Git index; the
worktree's real index is untouched. `source/` retains all five final files; `before/`
retains the three base files. No source or archive commit is included in this packet.

## Remaining G-023 work

The next distinct checks are an independent relational ownership-pass check (including
edge releases and metadata remapping), then native region admission/entry/exit-state
validation against an independent model. Reusing the same liveness/reaching-definition
solver would not provide independent evidence. The separately owned Core oracle and
finite native scalar expected vectors are complementary; neither closes every pass
invariant or full native translation validation. Lowered AST/table integrity also
needs its own bounded property statement and acceptance. No complete-gate claim follows
from this structural slice.

# ADR-0100: Only Bound Clean Programs Execute

- Status: accepted
- Date: 2026-08-30

## Problem

Checking and execution were separate calls connected only by convention. The public
tree-walker, bytecode compiler, VM, and test runner accepted any `Checked` plus any slice of
module units. A check containing diagnostics could therefore reach table entries the checker
deliberately did not produce. A missing prelude asserted, a reordered unit could execute the
wrong AST under another module's tables, and an invalid entry index panicked while checking.

`Checked` also exposed its world, tables, effects, and entry as mutable public fields. Safe
host code could erase a diagnostic or replace the entry after checking and invalidate every
backend invariant. Bytecode carried no identity tying it to the check that produced it, and
native code carried no identity tying it to its bytecode.

These are host failures caused by ordinary public API inputs, not guest panics.

## Decision

**Execution requires a clean check bound to the exact analyzed module assembly.**
`project::check_modules` records, in order, each module's name, path, exact source text, AST
identity, private analysis identity, and prelude status. `ModuleData::unit` is the only
constructor for a bound execution unit and carries that identity. Before either backend
executes or compiles, it verifies:

1. the check came from that assembly API;
2. the unit count, order, source, AST address, and private analysis identity still match;
3. the entry names a non-prelude module;
4. no module has syntax errors; and
5. the semantic check has no error diagnostic.

Failure is `ExecutionError`, never an assertion or an index panic. Main execution reports it
as a failed run; compilation and test execution return `Result`. A raw `check_program` over
ASTs remains useful to checker clients, but is deliberately not executable because it has no
source/module assembly to bind. It always appends and publishes the compiler's authentic
prelude by index. Prelude status in `ModuleData` is private metadata, never inferred from the
public display name or path, so neither a raw module name nor a legal host filename can
suppress or impersonate the prelude.

The REPL does not bypass this transition. It first checks its generated bare `main` only to
infer that function's canonical `uses` clause, then rebuilds the accumulated source with the
clause written and executes that exact clean check. Only the generated `main`'s provisional
`missing-effect` is excluded from the inference pass; effect errors on user-written items are
ordinary rejections.

`Checked`'s invariant-bearing fields are private and have read-only accessors. An invalid
entry index produces `invalid-entry-module` and a non-executable check instead of indexing
outside the module table.

The bound `ModuleData` AST is likewise exposed only through an immutable accessor. A host
may replace source/module objects and receive `UnitMismatch`, but safe code cannot mutate
the checked AST in place. Replacing a module in the same vector slot cannot reuse its AST
address to pass the guard because each analysis has a distinct private identity.

Compiled bytecode carries the private identity of its `Checked`; `Vm::new` refuses a
different check. Native code carries the private identity of its bytecode;
`Vm::new_native` refuses a different program. The internal constructors used after those
guards are crate-private.

## Rationale

Rechecking inside every backend would be safe but would duplicate work and still leave unit
ordering implicit. Assertions would detect mistakes but turn a recoverable API error into a
host panic. A lifetime-only wrapper cannot cover stored bytecode or modules reanalyzed by a
persistent service. Binding the stages with private identities and immutable checked state
keeps the existing query model while making invalid transitions unrepresentable to backend
internals.

Exact source, path, AST-address, and analysis-identity checks are all retained. Pointer
identity alone would miss source edited in place and can be reused when a vector element is
replaced; source equality alone would admit an unrelated recovered AST. A finite
non-cryptographic fingerprint cannot mean exact under adversarial input. The private token
and immutable AST close both aliasing cases without hashing, while the textual checks keep
stale metadata explicit before either backend can index semantic tables.

## Revisit if

The compiler moves to an owning immutable program database whose query revision is itself a
stable execution token. That revision may replace the current assembly binding, but the
public clean-program transition remains fallible and bytecode remains tied to its producer.

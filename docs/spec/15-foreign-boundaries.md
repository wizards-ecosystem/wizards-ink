# Wizzy Spec, 15. Foreign boundaries (v0.3)

This chapter defines the two declarations that cross out of Wizzy, `binding` for a native
library and `component` for a Wasm component, the evidence class every foreign reach
carries, and the entry that lets foreign code call a Wizzy callable.

Decision: [ADR-0128](../decisions/0128-there-are-two-foreign-boundaries.md) names the two
boundaries; [ADR-0195](../decisions/0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md)
decides the binding declaration and its runtime,
[ADR-0196](../decisions/0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)
the component declaration, and
[ADR-0197](../decisions/0197-evidence-is-a-set-a-wrapper-cannot-shrink.md) the evidence set.
Core: `[S-BINDING]`, `[S-COMPONENT]`, `[G-EVIDENCE]` and `[R-DIRTY]` in
[the Core rules](../formal/core.md).

**Status.** The declarations parse, format and validate (`implemented`, `tested` by
`crates/wizc/tests/foreign_spine.rs`), and the dirty entry, the evidence set and the
`component-trap` failure cause exist. A `component` declaration produces its wrappers and
runs on the bytecode VM (`implemented`, `tested` by `crates/wizc/tests/component.rs`); native
code is not called yet, so an accepted `binding` is checked and otherwise unused. A launch that
holds no lock for a component's artifact refuses to run it (`component-unlocked`): the lock file
itself is the package lane's.

## Declarations

`binding` and `component` are words only at the head of an item, followed by a name and
`from`. Elsewhere `binding` is an ordinary name, and `component` stays a reserved word
([chapter 1](01-lexical.md#keywords)). Each declaration is a block of clauses, one per
line. A clause is a word, then words, numbers and strings; a word may contain hyphens, so
`size-or-error` is one word.

```wzi
binding zstd from "libzstd" {
    abi c
    trust trusted-native
    affinity any
    twin zstd_twin
    error ZstdError

    fn compress(dst: inout Bytes, src: read Bytes, level: Int32) -> Result<Int, ZstdError>
        symbol "ZSTD_compress"
        returns size-or-error
        blocking bounded
        callbacks none
        reentrancy none
        cleanup none
}
```

### Binding clauses

Every field of the contract is written; nothing is read from a C header, and a missing
clause is `foreign-missing-clause`.

| Clause | Where | Takes |
| --- | --- | --- |
| `abi` | header | `c` |
| `trust` | header | `trusted-native`, `opaque-native` |
| `affinity` | header | `any`, `loader` |
| `twin` | header | a module name, or `none` |
| `error` | header | the error enum's name |
| `resource R cleanup "symbol"` | header, any number | optionally ending `transfer yes` |
| `symbol` | function | the C symbol, one string of letters, digits and underscores |
| `returns` | function | `value`, `status`, `size-or-error`, `handle`, `nullable-handle` |
| `blocking` | function | `none`, `bounded`, `unbounded` |
| `callbacks` | function | `none`, or `<parameter> via <n> abort <integer>` |
| `reentrancy` | function | `none` |
| `cleanup` | function | `none`, or a C symbol as a string |
| `uses` | function, optional | an effect row of declared effects; a name no module declares is `unknown-effect` |

A function's clauses follow its signature, one per line. `read T` is borrowed for the call
([chapter 5](05-functions.md#read-parameters)); `borrow` is not a word. `returns` pairs with
the signature: `status` with `Result<(), E>`, `size-or-error` with `Result<Int, E>` where
`E` is the header's `error` enum, `handle` with a declared resource, `nullable-handle` with
that resource as an `Option`, and `value` with a scalar. A resource name is written once per
binding. `inout` crosses only on `Bytes`, as a writable region.

A function parameter is a callback only where the function's `callbacks` clause names it, once
per function. It crosses as two C arguments, the thunk and then its context, and `via n` is the
index of the context, the argument after the thunk. The callback's own parameters and result are
scalars, and it returns nothing or a scalar.

### Component clauses

A component names the WIT world it implements with `world "package:namespace/world"`, then
lists its `import f(params) uses <row>` lines, its `resource R { fn ... }` blocks and its
exported `fn` signatures.

```wzi
component formatter from "formatter.wasm" {
    world "wizzy:plugin/formatter"
    import log(line: String) uses io
    resource Session {
        fn feed(s: read Session, text: String) -> Result<String, String>
    }
    fn open(width: Int32) -> Session
}
```

Signature types are the canonical ABI forms: numbers by width, `Bool`, `String`, `Bytes`,
`List`, `Option`, `Result`, tuples and the component's own resources.

## Instantiating a component

A component is a Wasm component run by wasmtime 48 without WASI
([ADR-0196](../decisions/0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)).
The declaration generates ordinary Wizzy items beside it, so `component formatter` above is
used like this:

```wzi no-parse
fn tidy(body: String) -> Result<String, String> uses io {
    let plugin = formatter.instantiate(log: fn(line: String) { print(line) })
    let session = plugin.open(80)
    session.feed(body)
}
```

| Generated item | Is |
| --- | --- |
| `struct Formatter` and `let formatter` | The value `formatter.instantiate(...)` is called on |
| `resource FormatterInstance` | The linear instance; its `close` drops the store |
| `fn instantiate(_, log: fn(String) uses io)` | One callable per declared import, each held to its `uses` row |
| One `fn` per declared function | Takes `read FormatterInstance` first, so `plugin.open(80)` reads by dot call |
| `resource Session` and its methods | The linear guest resource; `close` runs the guest's destructor |

The imports are labeled arguments (`log: ...`), as every call's labels are
([chapter 5](05-functions.md#argument-labels-and-defaults)); a named function is as good as a
closure. `plugin` and `session` are linear and close at the end of `tidy`, newest first. The
generated names are the compiler's: `component_instantiate`, `component_call` and
`component_close` are the primitives the wrappers call, and writing one by hand is
`error[component-primitive]`.

**Imports are Wizzy callables and nothing else.** The guest can call the callables handed to
`instantiate` and nothing more. An artifact that imports anything the declaration does not list,
every `wasi:*` interface included, is `error[component-import-denied]` naming that import, raised
before any guest code runs; an artifact that does not import a declared import, or whose exports,
signatures or interface package differ from the declaration, is `error[component-world-mismatch]`.
A compiled component carries no world name, so a world is identified by what it imports and
exports, and the `world` clause names the package its exported interfaces must sit under. Both
refusals, and the digest check below, panic at the `instantiate` call.

**Task-bound.** An instance and a resource are not `Transfer` ([ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md)):
the checker marks the nominals a declaration generates as task-bound, so a channel send or a `spawn` capture of one is
`missing-bound` with the reason "a component's instance or resource stays on the task that created it (ADR-0196)". A public
component also declares them `opaque`, so no other module can build one. A later record may give them `Transfer`.

**Authority.** Calling into a component can run any callable it was handed, so every wrapper
exercises the union of the declared imports' rows: a function that calls `session.feed` needs the
`uses` that `log` declares. A callable handed to `instantiate` is held to its import's row (an import that writes no `uses` has an empty ceiling, so only an authority-free callable fits), and a
closure or named function that may suspend is `error[callback-suspends]` where it is handed over
([the dirty entry](#the-dirty-entry-and-the-failure-cause)). The class is `component-enforced`:
every wrapper of an export carries that evidence, and it joins into its callers.

**Lock.** The launch holds the sha256 of each artifact, and the artifact is read, hashed and
checked against it before it is compiled: a different file is `error[component-digest-mismatch]`,
and a launch with no digest for it is `error[component-unlocked]`. The artifact path is relative
to the project and may not leave it.

**Values.** A call crosses by the canonical ABI through wasmtime's dynamic `Val` API:

| Wizzy | WIT |
| --- | --- |
| `Bool`, `Int8` to `Int64`, `Int`, `Uint8` to `Uint64` | `bool`, `s8` to `s64`, `u8` to `u64` |
| `Float32`, `Float64`, `Float` | `f32`, `f64`, `f64` (a `Float` refuses `NaN` and infinity) |
| `String`, `Bytes` | `string`, `list<u8>` |
| `List<T>`, `Option<T>`, `Result<T, E>`, tuples | `list<T>`, `option<T>`, `result<T, E>`, `tuple<...>` |
| the component's own resource | `own<R>` by value, `borrow<R>` as a `read` parameter |

A value of any other type has no canonical form (`unsupported-boundary`, reason `shape`). A WIT
`own` is linear and closed exactly once; a `borrow` lasts for the call, and the canonical ABI
refuses to remove a lent `own`. A resource crosses only as a whole parameter or result of an
export, and a method's first parameter is the resource as `read`.

**Traps.** A trap in the guest is `FailureCause::ComponentTrap` with the component, the instance,
the trap code (`unreachable-code-reached`, `out-of-bounds-memory-access`, ...) and the message.
The instance is poisoned, its store is dropped and its resources are closed at the boundary
(FD-12); the next instance works. A Wizzy panic or resource limit inside an import traps the
instance too, and the original failure is the one raised at the call. Only the synchronous
canonical ABI is admitted: an asynchronous option is `error[unsupported-boundary]` with the reason
`async-canonical-abi`, and an import that is not a function is the reason `import-kind`.

**Calls.** A component call is dirty: it is not a cancellation point, and a cancellation requested
during it is delivered at the next checkpoint after it returns. It is bounded only by the guest;
M2 sets no fuel or epoch budget. A call may not re-enter the instance it is running in. The
observation stream records `foreignBegin` and `foreignEnd` for the call and for every dirty entry
under it.

## Refusals

A clause outside its closed vocabulary is a named error. `foreign-vocabulary` names the word
and the closed set; the others are `foreign-unknown-clause`, `foreign-duplicate-clause`,
`foreign-missing-clause`, `foreign-clause-shape`, `foreign-symbol`, `foreign-return-mismatch`,
`component-world-form` and `duplicate-foreign-name`. A shape the call mechanism cannot
reach is `error[unsupported-boundary]`, and its message names one closed reason:

| Reason | Meaning |
| --- | --- |
| `shape` | More than eight C arguments or two floating ones, a type outside the table, or a type with no canonical ABI form |
| `variadic` | A variadic C function |
| `aggregate-by-value` | A tuple or collection that would cross by value |
| `callback-context` | A `callbacks` clause naming no function parameter or not the argument after its thunk, or a function parameter no `callbacks` clause names |
| `callback-duration` | A callback retained past the call |
| `async-canonical-abi` | A component using the asynchronous canonical ABI |
| `import-kind` | A component import that is not a function the declaration lists |

The checker produces `shape`, `aggregate-by-value`, `callback-context` and `import-kind`
from the declaration; `async-canonical-abi` and the `import-kind` of an artifact import are
produced where the component runtime reads the artifact, and `variadic` and
`callback-duration` where the native loader does. The component runtime's other refusals are
`component-import-denied`, `component-world-mismatch`, `component-digest-mismatch`,
`component-unlocked` and `component-invalid`.

## Evidence

Every callable carries an evidence set, and a class is removed only by removing the reach.
The classes run from the weakest claim to the strongest hazard: `proved`,
`component-enforced`, `trusted-native`, `opaque-native`. A callable's set holds one entry
per foreign function or export it reaches, joined by union through direct calls, interface
calls and stored callables as capabilities are; the headline class is the highest in the
set, and an empty set renders as `proved`. `wzi capabilities` prints an `Evidence` line per
declaration, the query API carries `callable.evidence`, and `wzi capabilities
--explain-evidence` prints this table:

| Class | Type | Authority | Simulation | Memory isolation | Crash containment |
| --- | --- | --- | --- | --- | --- |
| `proved` | Compiler checked every line | Derived from inferred effects and held under the declared ceiling | Inside; every effect crosses the driver | Value semantics; no foreign memory | A panic is FD-02 and can be supervised |
| `component-enforced` | Checked at the WIT signature; values cross by the canonical ABI | Exactly the callables handed at instantiation; the boundary enforces it | Inside by construction: the handed callables are Wizzy and are replaced | The component's own linear memory and store | A trap is FD-12 and can be supervised; a call is not preemptible |
| `trusted-native` | The wrapper is checked against the contract; the callee is not | The contract's `uses` row, trusted | Stops at the call; the declared twin answers under simulation | None; the library shares the address space | None; a native crash is FD-13 |
| `opaque-native` | Nothing is claimed about the callee | Full-authority-equivalent, whatever the contract says | Stops at the call; a `twin none` is refused under simulation | None | None; a native crash is FD-13 |

`opaque-native` is reported as full-authority-equivalent, as `proc.spawn` is. A class
describes what is proved about a reach; it grants no authority.

## The dirty entry and the failure cause

Foreign code reaches a Wizzy callable only through the dirty entry, `[R-DIRTY]`: the callable
runs to completion on the current task with no scheduler turn, no cancellation delivery and no
park. It is lawful only for a callable whose summary has no `suspend` fact, and a named
function that parks is `error[callback-suspends]`, naming the call it parks at
([ADR-0078](../decisions/0078-contracts-use-clauses-not-closed-syntax.md)). A closure has no
summary of its own: one handed to a component's `instantiate` is checked
where it is handed over, by the calls it makes, and any other that tries to park fails the entry
with the same name. A deadlock
or a failed scope of the outer task waits for its next checkpoint, and the entry's teardown
leaves the deferred drops of the program to the machine. A panic or a
resource limit inside the entry is returned to the foreign call site, which re-raises it there
with the chain intact; cancellation requested during the call is delivered at the next
checkpoint after it returns. The guest-call budget applies inside the entry as anywhere
([chapter 7](07-errors.md#guest-call-depth-budget)).

A component's trap travels the same unwind as every other failure, with the host kind
`component-trap` and the payload of its component, instance, trap code and message. The
instance is poisoned and its store dropped at the boundary, and a supervisor can contain it.

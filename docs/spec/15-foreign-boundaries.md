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
`component-trap` failure cause exist. Nothing calls native code or a component yet: no
declaration produces a callable until the wrappers land with the runtimes, so an accepted
declaration is checked and otherwise unused.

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
from the declaration; the others are produced where the loader and the component runtime
read the artifact.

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
summary of its own, so one that tries to park fails the entry with the same name. A deadlock
or a failed scope of the outer task waits for its next checkpoint, and the entry's teardown
leaves the deferred drops of the program to the machine. A panic or a
resource limit inside the entry is returned to the foreign call site, which re-raises it there
with the chain intact; cancellation requested during the call is delivered at the next
checkpoint after it returns. The guest-call budget applies inside the entry as anywhere
([chapter 7](07-errors.md#guest-call-depth-budget)).

A component's trap travels the same unwind as every other failure, with the host kind
`component-trap` and the payload of its component, instance, trap code and message. The
instance is poisoned and its store dropped at the boundary, and a supervisor can contain it.

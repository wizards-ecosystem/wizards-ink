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

**Status.** The declarations parse, format and validate (`implemented`), and the dirty entry, the evidence set and the
`component-trap` failure cause exist. A `component` declaration produces its wrappers and
runs on the bytecode VM (`implemented`, `tested` by `crates/wizc/tests/component.rs`). A `binding`
declaration produces its wrappers and calls the library through the closed shape table on the
bytecode VM and as native code (`implemented`). On the VM it is `tested` against vendored SQLite
and a callback fixture by `crates/wizc/tests/native_binding.rs` and against zstd by
`crates/wizc/tests/package_interop.rs`; no test runs a binding as native code. `wzi run` and `wzi test` pass the libraries and the component digests `wzi.lock` holds to the launch as `Sources`
([chapter 14](14-packages.md#build-plugins)). A component artifact the lock covers is one a locked package ships under
`src/`, held by that package's name and the artifact's, so two packages may ship the same file name; a registry package's
is read from the cache and a path dependency's from its own directory. A component built into the root project has no row yet. A launch
that holds no lock for a component's artifact or a binding's library refuses to run
(`component-unlocked`, `native-unlocked`).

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
        callbacks none
        reentrancy none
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
| `callbacks` | function | `none`, or `<parameter> via <n> abort <integer>` |
| `reentrancy` | function | `none` |
| `uses` | function, optional | an effect row of declared effects; a name no module declares is `unknown-effect` |

A function's clauses follow its signature, one per line, and every clause line after a function
is that function's until the next `fn`, so the header's clauses come before the first function. `read T` is borrowed for the call
([chapter 5](05-functions.md#read-parameters)); `borrow` is not a word. `returns` pairs with
the signature: `status` with `Result<(), E>`, `size-or-error` with `Result<Int, E>` where
`E` is the header's `error` enum, `handle` with a declared resource, `nullable-handle` with
that resource as an `Option`, and `value` with a scalar. A resource name is written once per
binding. `inout` crosses only on `Bytes`, as a writable region. The `error` enum is declared or
imported by the binding's module, takes no type parameters and has the `from_code` the wrapper
calls (see **Results**), and a `twin` other than `none` is a module the binding's module imports;
either word naming anything else is `foreign-clause-name`, whether or not a function uses it yet.

A function parameter is a callback only where the function's `callbacks` clause names it, once
per function. It crosses as two C arguments, the thunk and then its context, and `via n` is the
index of the context, the argument after the thunk. The callback's own parameters and result are
scalars, and it returns nothing or a scalar.

### Calling a binding

The declaration generates ordinary Wizzy items beside it, so `binding zstd` above is used like this:

```wzi no-parse
fn pack(out: inout Bytes, body: Bytes) -> Result<Int, ZstdError> {
    zstd.compress(&out, body, 3)
}
```

| Generated item | Is |
| --- | --- |
| `struct Zstd` and `let zstd` | The value `zstd.compress(...)` is called on |
| One `fn` per declared function | Takes `read Zstd` first, so a call reads `zstd.compress(...)` |
| `resource R` and `fn close(owner: R)` | One per `resource R cleanup "symbol"` clause: a linear `Int` handle, and the cleanup symbol as its only consumer |

The wrapper is the only code that reaches native code, and it does so through two primitives,
`native_twin` and `native_call`; writing one by hand is `error[native-primitive]`. A wrapper's
parameters keep their declared names, and every other name it binds, such as its receiver or a
local, is the word it is based on, or that word with the least number from 2 after it, that no
name already in scope there is. Two words that would name one type are `foreign-word` on the
second. Every
resource is a task-bound nominal unless its clause ends `transfer yes`, as a component's are.
Arguments cross by the table below. A resource parameter must be `read` and crosses as its handle;
one that is not `read` is `foreign-clause-shape`, because only `cleanup` consumes a resource.

| Wizzy | C |
| --- | --- |
| `Bool`, `Int8` to `Int64`, `Int`, `Uint8` to `Uint64` | One integer argument, widened to 64 bits by its declared signedness |
| `Float`, `Float64` / `Float32` | `double` / `float`; a `Float` refuses `NaN` and infinity both ways |
| `read Bytes`, `inout Bytes` | A pointer and a length (`size_t`); the region is a copy for the call, and an `inout` one comes back as the argument's new value |
| `read String` | A NUL-terminated copy; an embedded NUL is a wrapper refusal |
| a `read` resource | Its handle, never null |
| a callback | Two arguments, its thunk and then its context |

**Results.** The wrapper reads the C return by the `returns` clause. `value` is read at the
declared width (a register's upper bits are not trusted). `status` is a C `int`: zero is `Ok(())`
and anything else is `Err(E.from_code(code))`. `size-or-error` is a signed 64-bit `size_t`: a
negative value is `Err(E.from_code(value))` with the value as returned (zstd's `-70`), and a
non-negative one is `Ok` and may not exceed the length of the first `inout Bytes` argument. `handle`
is a pointer that is never null, and `nullable-handle` is `None` for null. `from_code` is a
module-level `pub fn from_code(Int64) -> E` of the enum's module; when the enum is imported, the
binding's module imports that module too (`import errors` and `import errors.E`) and the wrapper
calls `errors.from_code`.

**Checks.** Every check belongs to the wrapper, and a violation is a panic whose message begins
`native contract violated:`, which a supervisor can contain: the width of each argument, a NUL in
a `String`, a null or closed handle, a result larger than its region, a null `handle` result,
reentrancy, affinity and a retained callback. `reentrancy none` refuses a binding call made from
inside a callback of another. `affinity loader` refuses a call from an OS thread other than the one
that linked the library for this launch. A C error code is not a violation: it is an `Err`.

**Callbacks.** A callback parameter is held to its own row (`fn(Int) -> Int uses io`, authority-free
when none is written), the wrapper declares the union of those rows, and a callable that may
suspend is `error[callback-suspends]` where it is passed. `callbacks <p> via <n>
abort <a>` fixes the C layout: the callback is the pair of adjacent arguments, the thunk at
`n - 1` and its context at `n`. The thunk's own C parameters are the context first, then the
callback's parameters, as in `sqlite3_exec`'s `int (*)(void *, int, char **, char **)`. The thunk
enters Wizzy through the dirty entry. A panic or a resource limit inside the callback is stored,
the thunk returns `a` to foreign code (and returns it without entering Wizzy again for the rest of
the call), and the wrapper raises the stored failure at its call site on return with the callback's
chain intact. Cancellation requested during the call is delivered at the next checkpoint after
it. A callback used after its call returned, from another OS thread, or re-entrantly returns its `abort`
value to foreign code and is a violation naming `callback duration`, raised when its owner's next
binding call returns.

**Lock and launch.** The launch holds, for each library, its target, sha256 and path
(`LockedLibrary` in `Sources`, the same carrier as a component's digest). A target is written
`<architecture>-<os>`, such as `x86_64-linux`. A library is named once per target and its path is
relative to the project and may not leave it; either failing is `error[native-library-invalid]`.
The shape table's premise holds on 64-bit x86-64 and AArch64, and a launch on any other target
refuses every binding with `error[unsupported-boundary]`, reason `shape`. A library's initializers
are native code of its binding, so a launch loads the library of a binding only when the entry (for
`wzi test`, the test block) reaches it and, under a restricted launch, a `native:` grant names it; the
library of a binding nothing reaches is never loaded, and a call of a binding outside that set is a
contract violation, never a load
([ADR-0223](../decisions/0223-eight-corrections-close-the-security-audit.md)). Before `main` runs, after the
authority check and on the launching thread, the launcher opens each such binding's file once and hashes
the bytes through that handle (`error[native-digest-mismatch]` names the library, target and both
digests), then loads what it hashed. On Linux it copies the hashed bytes into a sealed anonymous file (`memfd_create`, then
sealed against writing, growing and shrinking) and calls `dlopen(RTLD_NOW | RTLD_LOCAL)` on
`/proc/self/fd/<n>` for that copy, so the bytes mapped are the bytes whose digest was checked. On other
Unix systems it writes the hashed bytes to a new file with mode 0400 in the temporary directory and loads
that copy, so another user can neither write it nor, in a sticky or private temporary directory, replace it
before it loads; a process of the same user can. A temporary directory mounted `noexec` refuses the load.
On every Unix system the loaded file is a copy, so a dependency the library names by `$ORIGIN` or
`@loader_path` is looked for beside the copy, not beside the original. On Windows
it calls `LoadLibraryExW` with the handle still held open without write or delete sharing, searching
only the library's own directory and System32. The launcher then looks up every `symbol`, every
resource's `cleanup` (`error[native-symbol-missing]`), and checks that each address lies in the verified
library itself, compared by object: the link map on Linux; on macOS and the BSDs the image name the
loader reports, which must be the private copy this process created for that load; the module on Windows,
which also catches a forwarded export. A symbol that resolves into a library the verified one
links is `error[native-symbol-missing]` saying it resolves outside the verified library, and a target with
no such check refuses every symbol. A symbol is found only after its library loaded, so its library's
initializers have run when a missing symbol is refused; the refusal still comes before `main`. A process holds one loaded library per verified
digest: concurrent launches of one digest wait for its single load, a library is never unloaded, and
the descriptor it was loaded from stays open for the life of the process, so its number never comes to
name another file. A binding with no lock entry is `error[native-unlocked]`. The
lock pins the named library only: a library it links against is resolved by the operating system's
loader and is not hashed, and no binding can name a symbol in it.

**Simulation.** Under `SimulationDriver` no library is opened. Each call asks the driver, which
records the driver request `native(binding.fn, args-digest)` (a resource's cleanup is
`binding.Resource.close`), honours a `ScriptedFault` on `native:<binding>.<fn>` as a panic, and
answers from the binding's `twin`: a module whose public
functions have the binding's names and signatures, imported by the binding's module and sharing
its error enum through a third module. A twin answers as the library does at the handle: a
`handle` or `nullable-handle` function's twin returns the raw handle as an `Int` (`0` for null), a
`read R` parameter reaches the twin as its handle `Int`, and the wrapper builds the resource from the
result as from the library's. A twin is held to the same argument checks and the same entry
nesting check as the library, and its call is traced as a native `foreignBegin` and `foreignEnd`.
A twin whose signatures differ is an ordinary type error at the declaration, and `twin none` is `error[native-twin-none]` when a simulated run first calls the
binding.

**Backends.** A body that calls native code runs on the bytecode VM and as native code. A standalone
executable opens a locked library on the GNU Linux runtime, and the static musl linker refuses a
launch that opens one. The portable image refuses the primitives as builtins outside its runtime.

**Callers.** "C calling a Wizzy export" is this: a C library invoking a Wizzy callable through a
thunk during a binding call, the only form that exists before G-109; `cb_export` is its acceptance
program. A native crash is FD-13 and is not supervisable.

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

A component is a Wasm component run by wasmtime without WASI
([ADR-0196](../decisions/0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)).
The declaration generates ordinary Wizzy items beside it, so `component formatter` above is
used like this:

```wzi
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
`missing-bound` with the reason "a component's instance or resource stays on the task that created it". A public
component also declares them `opaque`, so no other module can build one. A later record may give them `Transfer`.

**Authority.** Calling into a component can run any callable it was handed, so every wrapper
exercises the union of the declared imports' rows: a function that calls `session.feed` needs the
`uses` that `log` declares. A callable handed to `instantiate` is held to its import's row (an import that writes no `uses` has an empty ceiling, so only an authority-free callable fits), and a
callable that may suspend is `error[callback-suspends]` where it is handed over
([the dirty entry](#the-dirty-entry-and-the-failure-cause)). The class is `component-enforced`:
every wrapper that runs guest code carries that evidence, and it joins into its callers. A call of an
export or a method names it (`component formatter.open`, `component formatter.Session.feed`), closing a
resource names its destructor (`component formatter.Session.close`), and `instantiate` and the
instance's `close` name the instance (`component formatter`).

**Lock.** The launch holds the sha256 of each artifact, and the artifact is read, hashed and
checked against it before it is compiled: a different file is `error[component-digest-mismatch]`,
and a launch with no digest for it is `error[component-unlocked]`. A digest is held for the package
that declares the component and the artifact it names, so another package's file of the same name is
never the one read. The artifact path is relative to its package and may not leave it
(`error[component-invalid]`).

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
during it is delivered at the next checkpoint after it returns, or when an import the call made
returns, unless cleanup shields the task. Every instantiation, export call and resource drop starts
with 2^30 units of wasmtime fuel, about one per Wasm operator; a call that burns them ends as
`FailureCause::ResourceLimit` with the budget `component-fuel`, and its instance ends as a trap ends one.
Fuel counts guest work only, so a seeded or replayed run ends at the same operator. While a call runs,
a pending host signal, on a driver that takes host signals, ends it at the guest's next epoch check and
is delivered as any host signal is; a simulated run's scripted signals never end a guest call
([ADR-0223](../decisions/0223-eight-corrections-close-the-security-audit.md)). Its memory is bounded by the boundary: an instance holds
at most four linear memories of at most 1 GiB each, sixteen tables of at most 2^20 elements and
sixty-four core instances, and a guest that grows past a limit traps and is contained as any trap
is. A call may not re-enter the instance it is running in. The
observation stream records `foreignBegin` and `foreignEnd` for the call and for every dirty entry
under it.

**Audit.** Under `--audit` an instantiation and each export call is an `exercised` event, and a refused import, a
world or digest mismatch, a trap and an unsupported shape is a `denied` event, each with boundary `component` and the
operation `<component>.<fn>` or `<component>.<refusal code>`. The enforcer is `component-isolation`, and
`unsupported` for `unsupported-boundary`. Each of these events carries `evidence: "component-enforced"`.

A binding call is an `exercised` event with boundary `native`, the operation `<binding>.<fn>` and `evidence`
set to the binding's class. The enforcer is `trusted-native` for a `trusted-native` binding. For an `opaque-native`
binding nothing holds the line, so it is `unsupported`. The report's `summary.unacknowledged` lists, sorted and once
each, the `opaque-native` bindings that ran and that the root `wzi.toml` does not name under `[audit]`
([chapter 14](14-packages.md#the-package-file)), and `wzi run --audit` and `wzi test --audit` print
``warning[opaque-native]: binding `<name>` ran with full host authority and is not acknowledged under [audit] in wzi.toml``
to stderr for each. An acknowledged binding keeps its events and class and is left out of the list.

## Refusals

A clause outside its closed vocabulary is a named error. `foreign-vocabulary` names the word
and the closed set; the others are `foreign-unknown-clause`, `foreign-duplicate-clause`,
`foreign-missing-clause`, `foreign-clause-shape`, `foreign-symbol`, `foreign-return-mismatch`,
`foreign-clause-name`, `component-world-form` and `duplicate-foreign-name`. A shape the call mechanism cannot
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
produced where the component runtime reads the artifact. A retained callback is reported at run
time as a contract violation naming `callback duration`, and `variadic` has no spelling a
signature can reach. The component runtime's other refusals are `component-import-denied`,
`component-world-mismatch`, `component-digest-mismatch`, `component-unlocked` and
`component-invalid`; the native runtime's are `native-unlocked`, `native-digest-mismatch`,
`native-library-invalid`, `native-symbol-missing`, `native-twin-none` and `native-primitive`.

## Evidence

Every callable carries an evidence set, and a class is removed only by removing the reach.
The classes run from the weakest claim to the strongest hazard: `checked`,
`component-enforced`, `trusted-native`, `opaque-native`. A callable's set holds one entry
per foreign function or export it reaches, joined by union through direct calls, interface
calls and stored callables as capabilities are, and through every constant and default
argument it names, which reach each function they hold; the headline class is the highest in the
set, and an empty set renders as `checked`. `wzi capabilities` prints an `Evidence` line per
declaration, the query API carries `callable.evidence`, and `wzi capabilities
--explain-evidence` prints this table:

| Class | Type | Authority | Simulation | Memory isolation | Crash containment |
| --- | --- | --- | --- | --- | --- |
| `checked` | Compiler checked every line | Derived from inferred effects and held under the declared ceiling | Inside; every effect crosses the driver | Value semantics; no foreign memory | A panic is FD-02 and can be supervised |
| `component-enforced` | Checked at the WIT signature; values cross by the canonical ABI | Exactly the callables handed at instantiation; the boundary enforces it | Inside by construction: the handed callables are Wizzy and are replaced | The component's own linear memory and store | A trap is FD-12 and can be supervised; a call is not preemptible |
| `trusted-native` | The wrapper is checked against the contract; the callee is not | The contract's `uses` row, trusted | Stops at the call; the declared twin answers under simulation | None; the library shares the address space | None; a native crash is FD-13 |
| `opaque-native` | Nothing is claimed about the callee | Full-authority-equivalent, whatever the contract says | Stops at the call; a `twin none` is refused under simulation | None | None; a native crash is FD-13 |

`opaque-native` is reported as full-authority-equivalent, as `process.spawn` is: `wzi capabilities`
lists it among the inferred requirements as `opaque-native (full-authority equivalent)` with the
bindings reached. A class describes what is checked about a reach and claims no proof; these four are
not the evidence classes of [design/formal.md](../design/formal.md). A class grants no authority: a
restricted launch refuses a program that reaches a `trusted-native` or `opaque-native` binding unless
`--allow native:<module>.<binding>` names it, and prints `warning[unconfined-native]`, naming the
class, before `main` when it does. A `native:` grant that names no binding the program reaches is
refused ([ADR-0208](../decisions/0208-two-corrections-close-the-claims-audit.md),
[ADR-0212](../decisions/0212-a-restricted-launch-names-every-native-binding-it-runs.md)). The class
decides only how the reach is reported: the `trust` clause is written by the binding's author, and
no grant confines native code of either class.

## The dirty entry and the failure cause

Foreign code reaches a Wizzy callable only through the dirty entry, `[R-DIRTY]`: the callable
runs to completion on the current task with no scheduler turn, no cancellation delivery and no
park. It is lawful only for a callable whose summary has no `suspend` fact, and one handed to a
wrapper whose summary may suspend is `error[callback-suspends]` where it is handed over
([ADR-0078](../decisions/0078-contracts-use-clauses-not-closed-syntax.md)). The summary follows
the value: a closure by what it calls, a named function by its own, a local by what was bound to
it. A parameter's type says nothing of suspension, so a callable forwarded from a parameter is
checked at the entry: if it spawns, supervises or tries to park, the entry fails with the same name. A deadlock
or a failed scope of the outer task waits for its next checkpoint, and the entry's teardown
leaves the deferred drops of the program to the machine. A panic or a
resource limit inside the entry is returned to the foreign call site, which re-raises it there
with the chain intact; cancellation requested during the call is delivered at the next
checkpoint after it returns. The guest-call budget applies inside the entry as anywhere
([chapter 7](07-errors.md#guest-call-depth-budget)).

A component's trap travels the same unwind as every other failure, with the host kind
`component-trap` and the payload of its component, instance, trap code and message. The
instance is poisoned and its store dropped at the boundary, and a supervisor can contain it.

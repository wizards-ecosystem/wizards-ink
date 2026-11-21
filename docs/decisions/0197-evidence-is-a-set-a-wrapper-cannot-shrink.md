# ADR-0197: Evidence is a set a wrapper cannot shrink

- Status: accepted
- Date: 2026-11-09
- Amended by: [ADR-0208](0208-two-corrections-close-the-claims-audit.md) (`Proved` is `Checked`, spelled `checked`)
- Extends: [ADR-0128](0128-there-are-two-foreign-boundaries.md) (the four classes get a representation and
  every surface a rendering), [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) (audit
  mode reports the class), [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) (evidence joins
  through interface calls and stored callables as the ceiling does)

## Problem

ADR-0128 decided that every foreign reach is one of four classes (`proved`, `component-enforced`,
`trusted-native`, `opaque-native`) and that "a wrapper never erases the class of the code underneath it".
It did not say what holds a class, how two classes meet, or what each surface prints. Three things in the
tree disagree with it today.

**C13 again, from the other side.** ADR-0026 (lines 49-51) says "The manifest stays proved" for a
component; ADR-0128 says `component-enforced`. Without a representation, a function that calls a
component and one that calls only Wizzy print the same manifest line.

**The old top of the lattice is still implemented.** `FULL_AUTHORITY` in
[crates/wizc/src/authority.rs](../../crates/wizc/src/authority.rs) (lines 11-12) is
`["unsafe", "ffi", "proc"]`, and [design/authority.md](../design/authority.md) lines 143-145 keep the
bullet "anything reaching `unsafe.ffi`, `proc.spawn`, or dynamic code loading reports as **⊤
full-authority-equivalent**". ADR-0128 replaced `unsafe` and `ffi` with `opaque-native` and said so, and
`unsafe` and `extern` stay shut under ADR-0056, so those two names describe nothing a program can write.

**G-079's acceptance has no table.** The ROADMAP row ends "A reader sees exactly where type, authority,
simulation, memory isolation, and crash containment stop". Five dimensions and four classes make twenty
cells, and no page fills them.

**A wrapper is a function.** A public function that calls a `trusted-native` wrapper, stores the result,
and is itself called through an interface must still read as reaching native code. If the class were a
property of the wrapper only, the first caller would erase it.

## Program

[examples/v0.3/http_service.wzi](../../examples/v0.3/http_service.wzi) is the accepted program. Once it
compresses with zstd ([ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md))
and formats through a plugin ([ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)),
its capability listing reads as below. The spelling is the decided one:

```wzi no-parse
$ wzi capabilities service.wzi
io.print        proved
zstd.compress   trusted-native    (binding zstd, sha256:...)
formatter.open  component-enforced (component formatter, sha256:...)
service.pack    trusted-native    (binding zstd, sha256:...)
```

`service.pack` is a plain Wizzy function and carries the class of what it calls.

## Decision

**Evidence is a set that unions through calls, and a class is removed only by removing the reach.**
`EvidenceClass` is `Proved | ComponentEnforced | TrustedNative | OpaqueNative`, ordered from the
weakest claim to the strongest hazard, and its spellings in every surface are `proved`,
`component-enforced`, `trusted-native` and `opaque-native`. Each callable summary carries a new axis
`evidence: set of { class, via: ForeignId }` beside its captures, where `via` names a binding and a
function or a component and an export. The set is joined by union through direct calls, interface calls and
stored callables exactly as IX-04 joins ceilings, so a wrapper, a generic function, a closure, or a stored
row cannot lose an element; a callable that reaches no foreign code has the empty set, and `proved`
renders when the set is empty. The headline class of a callable is the highest class in its set, and the
whole set is always available. `FULL_AUTHORITY` keeps its spawn entry, and `ffi` and `unsafe` stop being effect names and become the rendering of
`OpaqueNative`: an `opaque-native` reach is reported as full-authority-equivalent, apart from the others,
as `proc.spawn` is. The class appears on every surface: `callable.evidence` in the query JSON (an
array of `{class, via}`, empty meaning `proved`); a third column in `wzi capabilities`; the manifest and
lockfile (`native = [{name, evidence}]`, the contract handed to ADR-0189's package work); `wzi doc`, beside
every foreign function and every public function that reaches one; audit mode, which reports each foreign
reach with its class and silences an `opaque-native` reach only through an `[audit]` acknowledgment in the
manifest; and diagnostics, each of which names the class it protects. `wzi capabilities
--explain-evidence` prints the table below.

| Class | Type | Authority | Simulation | Memory isolation | Crash containment |
| --- | --- | --- | --- | --- | --- |
| `proved` | Compiler checked every line | Derived from inferred effects and held under the declared ceiling | Inside; every effect crosses the driver | Value semantics; no foreign memory | A panic is FD-02 and can be supervised |
| `component-enforced` | Checked at the WIT signature; values cross by the canonical ABI | Exactly the callables handed at instantiation; the boundary enforces it | Inside by construction: the handed callables are Wizzy and are replaced | The component's own linear memory and store | A trap is FD-12 and can be supervised; a call is not preemptible |
| `trusted-native` | The wrapper is checked against the contract; the callee is not | The contract's `uses` row, trusted | Stops at the call; the declared twin answers under simulation | None; the library shares the address space | None; a native crash is FD-13 |
| `opaque-native` | Nothing is claimed about the callee | Full-authority-equivalent, whatever the contract says | Stops at the call; a `twin none` is refused under simulation | None | None; a native crash is FD-13 |

## Rejected

- **A single `native` flag on a callable.** It cannot say which of a function's reaches is a component,
  and a boolean has no join that survives a wrapper once two classes meet in one function.
- **The class as a property of the foreign function only.** A caller, a generic instantiation or a stored
  closure that reaches the function would lose it, which is the erasure ADR-0128 forbids; the set on every
  summary is what makes "never erases" a property of the join and not of discipline.
- **Keeping `unsafe` and `ffi` as effect names.** They name hand-written hazards ADR-0056 keeps shut. A
  manifest line `ffi` would describe a feature the language does not have, and `opaque-native` already
  carries its meaning.
- **A numeric trust score.** The classes differ in kind: the table's columns do not order the same way,
  and [ADR-0176](0176-performance-numbers-are-information-not-doors.md)'s reasoning against a number that
  decides applies here.
- **Silencing `opaque-native` by a flag at run time.** A policy flag reaches no reader of the manifest;
  an `[audit]` entry sits in the file the reviewer reads, and ADR-0129's audit mode already reports there.

## Interactions

- **Memory.** None. A class describes what is proved about a reach and moves no value.
- **Effects.** Evidence is a second axis beside effects and never an effect: `uses` rows still name
  authority, and a callable's effect row and evidence set are both joined through calls. The spawn entry, not
  `ffi` or `unsafe`, is `FULL_AUTHORITY`.
- **Authority.** The class is reported beside authority and is not authority. `opaque-native` is the top
  of the lattice, and a package policy that caps evidence compares against the set, not the headline
  (ADR-0190 shows the evidence of what an install adds). The `[audit]` acknowledgment is the only way
  `opaque-native` is silenced.
- **Concurrency.** The "crash containment" column says which classes a supervisor can contain
  ([ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md)): `proved` and
  `component-enforced` yes, `trusted-native` and `opaque-native` no.
- **Tooling.** Every surface in the decision is generated from the one summary field; `--explain-evidence`
  prints the same table the record holds, and a test compares them. `wzi doc` and the query API use the
  spellings above.
- **Native and component boundaries.** This record is where both are classified; the callee-side checks are
  in ADR-0195 and ADR-0196.
- **Self-hosting.** The self-hosted compiler's own substrate
  ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)) is `trusted-native` and says so on
  every surface.

## Migration status

Pre-baseline, landing at M2 under [ADR-0126](0126-stability-is-earned-in-stages.md). The query field and
column are additions. `ffi` and `unsafe` leave `FULL_AUTHORITY`; no program can reach them, so no manifest
a pinned project has seen changes. No migration epoch
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

## Acceptance

- `crates/wizc/tests/foreign_spine.rs` (retired on 2026-11-14; no tag holds it) (task C2): a wrapper, a generic function, a closure and a stored
  callable each carry the class of what they reach; two classes in one function render both; a function
  with no foreign reach renders `proved`.
- [`crates/wizc/tests/capabilities.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/capabilities.rs): the third column and `--explain-evidence` render the table, and the
  table in this record is compared with the output.
- `crates/wizc/tests/native_binding.rs` and `component.rs`: `callable.evidence`, `wzi doc`, audit mode and
  the lockfile `native` field show the class for the zstd, SQLite and formatter fixtures; an
  `opaque-native` fixture is reported until an `[audit]` entry silences it.
- `crates/wizc/tests/package_interop.rs` (task C9): the crucible's per-operation stop classes include the
  evidence class of each foreign reach.

## Rationale

The set is the smallest structure that keeps ADR-0128's promise. The language already joins a callable's
captures and ceilings through calls and stored rows (IX-04), so the new axis reuses a mechanism that exists
and is tested, and a wrapper cannot erase a class any more than it can erase a capture. Making `proved`
the empty set means the common case prints nothing new and a class appears only where there is something
to say.

The distinctions in the table are the ones the security record already makes. Capsicum and the
capability languages (Austral among them) treat the authority a program holds as the whole question; the
Deno study cited in [design/authority.md](../design/authority.md) shows what happens when a native reach
is listed as a peer of `fs.read`; and Java's foreign function API restricts native access to code that
opts in. Wizzy's version is stricter in one way: it reports the reach on every surface the reader uses,
and in one way weaker: it does not stop it, which is why `opaque-native` needs a written acknowledgment.

## Revisit if

A fifth kind of reach appears, such as a hardware-isolated native call that keeps a callee `proved`
(ADR-0128 names that case), or the table's columns stop describing the cost a reader needs, for example
if a component gains a cost the "crash containment" column cannot express.

**Amended 2026-11-15.** `EvidenceClass::Proved` is `EvidenceClass::Checked`, and its spelling on every surface, the empty set's rendering and the table's first row included, is `checked` ([ADR-0208](0208-two-corrections-close-the-claims-audit.md)). A restricted launch runs an `opaque-native` reach only when `--allow native:<module>.<binding>` names it, which the `[audit]` acknowledgment still does not grant.

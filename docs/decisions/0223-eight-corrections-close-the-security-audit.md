# ADR-0223: Eight corrections close the security audit

- Status: accepted
- Date: 2026-11-21
- Amended by: [ADR-0237](0237-a-launch-is-derived-from-the-verified-image-it-runs.md) (a launch is derived from the verified image's code)
- Amends: [ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) and
  [ADR-0212](0212-a-restricted-launch-names-every-native-binding-it-runs.md) in which libraries a
  launch loads and when a refusal comes, [ADR-0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md)
  and [ADR-0192](0192-package-integrity-is-identity-signature-and-drill.md) in what loading a lock
  checks and what `max_evidence` reads, [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)
  in what bounds a component call, [ADR-0188](0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md)
  in two address classes, and spec chapters [07](../spec/07-errors.md#guest-call-depth-budget),
  [13](../spec/13-effects.md), [14](../spec/14-packages.md) and [15](../spec/15-foreign-boundaries.md)
- Extends: [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (a second execution budget)

## Problem

The security audit of Wizzy's trust boundaries, read again by a second auditor on 2026-11-21,
confirmed five findings and narrowed four. Three of them are the law as written: spec 15 told the
launcher to open every declared binding's library before `main`, ADR-0195 claimed that a missing
symbol is refused before any native code runs, and spec 14 told `max_evidence` to read the evidence
class a lock row records. The rest are code that trusted a lock row, a symbol lookup, a guest or an
effect summary further than the records meant. Three findings are not fixed now and need saying where
limitations live.

## Program

The audit's probes, kept as fixtures in the tree. A program with a binding nothing calls, whose
library writes a file from its initializer
([`touch.c`](../../crates/wizc/tests/fixtures/native/touch/touch.c)):

```text
$ wzi run --deny-all           # before: dlopen ran the initializer, then native-symbol-missing
$ wzi test --deny-all          # before: the same, once per test block
```

A lock edited by hand beside a dependency's binding
([`fixtures/packages/native`](../../crates/wizc/tests/fixtures/packages/native)): a `[[trust]]` row
for a step named `ghost` that no `wzi.toml` declares, with a `[[library]]` row under it, passed
`wzi check` and `wzi audit` and supplied the library the binding loaded; and a row whose
`native = []` hid the dependency's `opaque-native` binding passed `max_evidence = "checked"`.

A binding whose verified library merely links libc:

```wzi no-parse
binding host from "cbx" {
    ...
    fn pid() -> Int32
        symbol "getpid"
        ...
}
```

printed a process id: `dlsym` on the library's handle searched its dependencies. A component export
`spin` that loops for ever held the VM thread past every supervisor and the first interrupt.

## Decision

**Each correction below is law from this date. Each record it changes names this record in a header
line and carries a dated note pointing here.**

1. **A library loads only for a binding the launch runs.** A library's initializers (ELF
   `.init_array`, `DllMain`) are native code of its binding, so a launch opens the library of a
   binding only when the entry reaches it and, under a restricted launch, a `native:` grant names it.
   An open launch opens every binding its entry reaches; nothing opens a binding no entry reaches, in
   any mode, so an unreached binding with no lock row no longer stops a run. `wzi test` holds each
   test block to its own reaches and grants. The set is opened at launch, after authorization and
   before `main`, on the launching thread, not at first call: `affinity loader` binds to that thread,
   the one-handle-per-digest registry is filled before any task runs, a digest or symbol refusal
   stays a refusal before `main` instead of a panic inside it, and a recorded or simulated run sees
   the same failure point at every replay. A call of a binding outside the set is a contract
   violation, never a load. An image carries no native reaches (limitation 8), so a launch from one
   opens nothing. `wzi check`, `capabilities`, `audit`, the language server, MCP and the REPL load no
   library, as before. Spec 15's "opens each declared binding's file once" and ADR-0195's "a digest
   mismatch or a missing symbol is a refusal before any native code runs" are corrected: a refusal
   comes before `main` and before any native code of a binding the launch does not run; a missing
   symbol is found only after its own library's initializers ran.
2. **Every lock row is derivable from the manifests and the verified sources.** Loading a lock
   (`wzi check`, `wzi audit`, `wzi run`, `wzi test`, the language server, and the launch's read of the
   lock's libraries) refuses `lockfile-stale`, naming the step, a `[[trust]]` row for a step the root
   `wzi.toml` does not declare; its `[[library]]` rows go with it, since a library row belongs to one
   trust row. `wzi add`, `wzi update` and now `wzi audit --acknowledge` write only the rows of declared
   steps. A lock with no package file beside it is read by nothing. The package facts the sources and
   package file determine, `native`, `components` and `plugins`, are recomputed at every load from the
   verified tree, and a row that disagrees is `lockfile-stale` naming the fact. The `declared` and
   `inferred` facts need the checker and stay `wzi audit`'s; `provenance` and `yanked` are limitation 8.
3. **Policy is judged on what the sources declare.** `max_evidence` and every other `[policy]`
   decision taken where a lock is made or loaded reads facts recomputed from the resolved, verified
   sources, never a lock row's text. The recomputation is the native fact's syntax read from each
   member's `src/` files, a parse and no check. Spec 14's "what is read" column changes accordingly.
4. **A binding takes only symbols its verified library defines.** After a symbol resolves, the
   loader checks that its address lies in the object that was verified and loaded, never by the
   library's locked path: on Linux (glibc) by the link map `dladdr1` reports against the handle's own
   (`dlinfo`), on macOS and the BSDs by the image `dladdr` names being the private copy this process
   created for that one load and nothing else (by its path or its resolved path), on Windows by the module
   `GetModuleHandleExW` names for the address, which also catches a forwarded export. Otherwise it is
   `error[native-symbol-missing]` saying the symbol resolves outside the verified library. A target
   with no such check refuses every symbol. A library a binding's library links against stays
   unhashed and is still loaded by the operating system, but no binding can name a symbol in it.
5. **A component call is metered and interruptible.** Every instantiation, export call and resource
   drop starts with 2^30 units of wasmtime fuel, about one per Wasm operator. A call that burns them
   ends as `FailureCause::ResourceLimit` with the budget `component-fuel` (limit 2^30, attempted
   2^30 + 1, the component as callee, the call as site), its instance is ended as a trap ends one, and
   a caller or a `supervise` receives it as any resource limit. Fuel counts guest work only, so a
   seeded, simulated or replayed run ends at the same operator every time; the budget is a constant of
   the toolchain, so the replay identity that holds the toolchain holds it. Epoch interruption is also
   on: while a call runs, the host checks every 10 ms, and after every import, whether a host signal
   is pending on a driver that takes them, and ends the call at the guest's next epoch check; the
   program then receives the signal as the scheduler delivers any host signal, so the first interrupt ends
   a looping guest with exit 130. A simulated driver's signals are scripted and never end a guest call,
   so simulation stays deterministic. A task cancelled while its import ran gets the cancellation when
   the import returns, unless cleanup shields it; between imports no Wizzy code runs on the VM thread,
   so nothing else can cancel it. ADR-0196's "M2 sets no fuel or epoch budget" no longer holds.
6. **A restricted launch refuses code whose effects are not fully known.** When the entry's summary
   is `unknown`, a restricted launch (and `wzi test`'s, and the REPL's) refuses, because no grant can
   be shown to cover it. No clean program reaches this today; it fails closed should one.
7. **Two IPv6 forms carry their IPv4 class.** The IPv4-translated form `::ffff:0:a.b.c.d` (SIIT) is
   unwrapped and admitted by its IPv4 address's class, and the local-use NAT64 prefix `64:ff9b:1::/48`
   (RFC 8215), whose embedding depends on the operator's prefix length and may translate to any
   private address, is internal as a whole. A name resolving to either is denied as ADR-0188 denies an
   internal address; the well-known `64:ff9b::/96` keeps its unwrapping.
8. **Three findings are stated as limitations and not fixed now.**
   - **Registry metadata has no freshness.** An owners file, a versions file and `yanked` are signed
     per package without a version or a snapshot, so whoever can write a registry directory can serve
     an older signed `owners.toml`, after a transfer letting a superseded key publish to consumers that
     locked before it, hide newer versions, or clear `yanked`, which no signature covers. A signed
     registry snapshot with a version and an expiry is decided before any public registry exists, at
     the public-preview milestone; ROADMAP's decision points hold it.
   - **Supervision bounds call depth and component fuel only.** A supervised child can exhaust process
     memory, which aborts the process, or hold its parent open through a `close` that blocks. A memory
     budget is a later record in ADR-0137's style.
   - **An image carries no native evidence.** A WIR-M image holds entry effects but no native or
     ambient reaches. Before any command runs an image from a file, launch authority is computed by
     the Rust substrate and never read from the image, the image's binding and component declarations
     are matched against the checked source's, and the load rule of item 1 applies to the computed
     set. G-109's row carries this requirement, as ADR-0214 defers image authority to G-109's record.

## Rejected

- **Load lazily at first call.** It would honour item 1 with fewer loads in an open launch, but it
  runs initializers at an arbitrary point inside the program, on whatever thread first calls, which
  breaks `affinity loader`, turns digest and symbol refusals into mid-run panics, and makes a recorded
  run's failure point depend on host files.
- **Keep loading every declared binding and refuse only ungranted reached ones.** The initializers of
  an unreached binding would still run under `--deny-all`, which is the finding.
- **Refuse a ghost `[[trust]]` row only at `wzi run`.** `wzi check` and `wzi audit`, the reviewer's
  tools, would keep printing nothing over a library no reviewed step produced.
- **Keep `max_evidence` on the lock's text and rely on `wzi audit` to catch a tampered row.** Policy
  that a lock edit defeats in review is no bound; the native fact costs a parse to recompute.
- **Compare the resolving object with the locked path.** The library is loaded from a private copy
  (sealed under `/proc/self/fd` on Linux), and the locked path names a file another process can
  replace, not the mapped object. Where the loader offers no object identity, macOS and the BSDs,
  the copy's name stands for it, because this process created that file for that load alone.
- **Bound a component call by wall-clock epochs alone.** Epochs are wall time, so a seeded run would
  end at a different operator on every machine; fuel is the deterministic budget and epochs only carry
  an outside stop.
- **Fix registry freshness now.** No public registry exists, and Gate 1's registry is a local
  directory its user writes; the snapshot role is a protocol version and a record of its own.

## Interactions

- **Memory:** none, beyond limitation 8's statement.
- **Effects:** an `unknown` summary is a refusal under a restricted launch; no clause changes.
- **Authority:** layer 3 of [design/authority.md](../design/authority.md): a restricted launch's grant
  now also decides which libraries load. The admission rule of ADR-0188 classifies two more forms.
- **Concurrency:** a component call no longer holds the VM thread past its fuel or a host interrupt.
  A cancelled task's call ends at its next import.
- **Tooling:** `wzi check`, `wzi audit` and every load report a stale lock row; `wzi audit
  --acknowledge` drops undeclared trust rows as `wzi update` does. A failure's JSON `budget` field takes
  `component-fuel`.
- **Native and component boundaries:** items 1, 4 and 5.
- **Packages:** items 2 and 3; loading a lock parses each member's sources once more.
- **Self-hosting:** limitation 8's image requirement binds G-109 and G-112.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). A run that declared an
unreached binding without a lock row now runs. A lock whose rows the package files do not account for,
or whose `native`, `components` or `plugins` fact differs from the sources, is refused until `wzi
update` rewrites it; the tree holds none. A binding naming a symbol its library does not define is
refused; the tree holds none. A component call past 2^30 fuel ends as a resource limit; the tree's
components finish far below it.

## Acceptance

`a_library_loads_only_for_a_binding_the_launch_runs_and_binds_only_its_own_symbols` in
`crates/wizc/tests/native_binding.rs` runs an unreached binding open, restricted and as a test block
under `--deny-all` with no load, loads the granted one, and refuses `getpid` through `cbx`.
`every_load_holds_the_lock_to_the_package_files_and_judges_policy_on_the_sources` in
`crates/wzi/tests/packages.rs` drives `wzi check`, `wzi audit` and `wzi run --deny-all` over the faithful
lock, the ghost row, the tampered fact and `max_evidence` on honest and tampered rows.
`a_trap_ends_its_instance_as_a_component_trap_and_a_runaway_call_as_a_resource_limit` in
`crates/wizc/tests/component.rs` ends the spinning export on its fuel.
`a_name_whose_address_embeds_an_internal_one_is_denied_and_a_public_translation_is_admitted` in
`crates/wizc/tests/host_net.rs` resolves both forms and a public NAT64 neighbour under simulation.
The epoch stop on a host interrupt and the macOS and Windows symbol checks are kept by review: no test
in the tree delivers a host signal during a component call, and the checks run on Linux only.
Item 6 has no reachable program.

## Rationale

Each correction draws the line where the record meant it: a grant decides what native code runs, and
initializers are native code; a lock records what the manifests and sources determine, so loading
recomputes what it can and refuses what nothing accounts for; a symbol belongs to the library whose
digest was checked; and a guest is bounded by a budget that replays and stopped by the same interrupt
that stops the rest of the program.

## Revisit if

A real component needs more than 2^30 fuel in one call, which makes the budget a declared option
recorded in replay identity as the call depth is; a hosted registry ships, which makes limitation 8's
first item a defect; the self-hosted compiler's images are launched from files, which brings the third
item due; or a target appears where a symbol's object cannot be shown, which needs its own check before
bindings run there.

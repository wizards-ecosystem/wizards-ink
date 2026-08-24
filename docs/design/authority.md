# Design: Authority — The Layered Capability Model

Decision: [ADR-0009](../decisions/0009-layered-authority.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) after the research pass
([research/authority.md](../research/authority.md)).

**Layers 1, 3 and 4 are built**; layer 2 — capability *values* — lands with the v0.3
runtime, and is what turns a whole-effect grant into a scoped one.

The original draft brief had four overlapping security mechanisms (effect labels,
capability values, in-language `allow`/`deny` blocks, hand-written package manifests)
with undefined relationships. Wizzy replaces that with **one job per layer**, drawing on
object-capability research (E, Pony, Austral) and Scala's Caprese capture-checking
("effects as capabilities"), distilled to something small:

```text
compile time   EFFECTS      what code CAN do          (proved by the compiler)
run time       CAPABILITIES what code MAY do          (authority = holding a value)
launch time    FLAGS        the outer sandbox         (shrinks the root capability)
install time   MANIFESTS    computed evidence         (derived from effects, never written)
```

## Layer 1 — Effects (compile time)

Static, machine-maintained labels: [effects.md](effects.md). They make behavior
*auditable*: `wzi effects` shows exactly which functions can touch the network. They do
not, by themselves, stop anything.

## Layer 2 — Capabilities are plain values (run time)

Authority is **possession of an unforgeable value**. Effectful stdlib primitives require
one:

```wzi
fn main(caps: Caps) uses io, fs.read, net {
    // caps is the root capability, injected by the runtime — the ONLY source of authority
    let data_dir = caps.fs.read_only("./data")     // attenuate: narrower authority
    let api = caps.net.host("api.example.com")     // this host only

    run_plugin(plugin, data_dir)    // the plugin can read ./data and do NOTHING else —
                                    // not because a sandbox watches it, but because
                                    // no other authority value exists in its world
}
```

- No new syntax: capabilities are ordinary struct values, passed as arguments, narrowed
  by ordinary methods. Code you didn't hand authority to *has none*. Each capability
  type's constructor is private to the runtime — that is the entire unforgeability
  story in a value-semantics language (ocap references are freely copyable; what matters
  is that nothing *mints* one from nothing).
- **Convenience mode is an effect, not a hidden global.** The friendly free functions
  (`fs.read_text(path)`) are sugar over an implicit capability parameter carried by the
  distinguished **`ambient` effect**. Cap-strict mode is simply "`ambient` is denied at
  this package/program boundary" — checked by the ordinary effect system. One stdlib,
  no second API; a dependency that leans on ambient authority shows `ambient` in its
  derived manifest, which the install diff renders as the honest red flag. (This closes
  the "two-stdlibs" ambient-authority hole the research pass found; CHERI's
  hybrid-mode lesson: convenient and strict code may coexist iff the boundary is visible
  in the type system.)
- This is the object-capability discipline: **no ambient authority (or ambient-as-
  declared-effect), attenuation by construction**. It is what makes third-party
  packages, plugins, and AI-written code safely runnable.
- Capabilities are **copyable values by default** — unforgeability, not linearity, is
  the security property. A capability is `resource`-typed
  ([resources.md](resources.md)) only when authority is fused with protocol state or
  aliasing is itself the hazard: `DbTransaction`, one-shot tokens, exclusive locks,
  revocation handles. Rule of thumb: linear when using it twice (or silently dropping
  it) is a bug. Attenuators on resource capabilities borrow, never consume.

## Layer 3 — Launch flags (the outer sandbox)

The deleted `allow { } / deny { }` language blocks return as *how you run a program* —
they simply shrink the root capability before `main` sees it:

```bash
wzi run app.wzi --allow io --allow fs.read
wzi run untrusted.wzi --deny-all            # main's caps grant nothing
```

**Built today, whole effects only.** A grant is a namespace — `--allow fs` covers both
halves of it — and the check happens *before* `main` runs: `main` takes no parameters, so
nothing it can reach is outside its ground effect set, which makes refusing to start an
exhaustive attenuation rather than a sampling one. A scoped grant
(`--allow net:api.example.com`) is **refused with a message** rather than silently widened,
because narrowing an effect to one target is a capability value and there are none yet.

Normatively: `--allow`/`--deny` **are** pre-`main` attenuation —
`wzi run --allow net:H` ≡ wrapping `main` with `caps.with(net: caps.net.host(H))`. One
attenuation semantics, one scope syntax, one error shape ("the capability you hold does
not include X"), two entry points. Nothing in the language.

## Layer 4 — Manifests (computed, never promised)

`wzi capabilities` computes a package's requirement set from the effect system — it
cannot lie, because it is derived, not declared. **Built**, in both halves: what running
`fn main()` can do, and what calling the package's public API can cause, each effect
naming the public functions it comes from. The derivation rule
([research/authority.md](../research/authority.md)):

- **Categories are sound**: the union of the package's *ground effects* (effects of its
  public API and init code, with effect variables excluded — a `retry(f)` middleware
  does not absorb its callers' effects).
- **Scopes are best-effort — with a committed path to soundness**: recovered today by
  constant-propagating literal arguments to attenuation calls
  (`caps.net.host("api.example.com")`) and labeled as observed attenuations. Since
  effects are capability capture sets at the core ([ADR-0023](../decisions/0023-theory-first.md),
  [effects.md](effects.md)), capture tracking can graduate scopes to soundness-backed
  claims — the manifest-soundness theorem in [formal.md](formal.md). Until then,
  honesty beats theater.
- **Escape hatches are top-of-lattice**: anything reaching `unsafe.ffi`, `proc.spawn`,
  or dynamic code loading reports as **⊤ full-authority-equivalent**, never as a peer of
  `fs.read` (the exact hole the NDSS Deno study found), and silencing it in the diff
  requires an explicit audit entry.

Scopes and the install-time diff below are not built: they need a package system, which
Wizzy does not have yet.

Approval is **diff-based, never list-based** — permission lists get rubber-stamped
(Android's measured ~84% grant rate); deltas get read:

```text
$ wzi add image-tools
image-tools 2.1 — changes since approved 2.0:
+ fs.write        NEW
+ proc.spawn      NEW  ⚠ full-authority equivalent
Approve? [y/N]
```

First install shows the full manifest once; upgrades show only deltas; acknowledgments
are recorded in the lockfile; CI fails on unacknowledged deltas. A dependency update
that gains authority is visible before any code runs.

## Why this is the whole design

Each layer answers one question, and composes with the next: the compiler proves what a
program can do (effects) → the program controls what its parts may do (values) → the user
controls what the whole program may do (flags) → the ecosystem sees all of it (manifests).
No mechanism duplicates another; deleting any one reopens a hole. Unsafe/FFI code (a
far-future concern) is capability-gated too: `unsafe` blocks require the `caps.unsafe`
value, making their introduction conspicuous in review diffs.

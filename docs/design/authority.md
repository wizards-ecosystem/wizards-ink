# Design: Authority — The Layered Capability Model

Decision: [ADR-0009](../decisions/0009-layered-authority.md). Runtime lands v0.3.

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
  by ordinary methods. Code you didn't hand authority to *has none* — including
  transitively, because there is no ambient global (`std.fs` free functions like the
  v0.1 `fs.read_text` become thin wrappers that thread a default capability, and
  cap-strict mode disables them).
- This is the object-capability discipline: **no ambient authority, attenuation by
  construction**. It is what makes third-party packages, plugins, and AI-written code
  safely runnable.
- `resource` types ([resources.md](resources.md)) compose here: a capability that must
  not be duplicated (a database transaction) is a `resource` capability.

## Layer 3 — Launch flags (the outer sandbox)

The deleted `allow { } / deny { }` language blocks return as *how you run a program* —
they simply shrink the root capability before `main` sees it:

```bash
wzi run app.wzi --allow net:api.example.com --allow fs.read:./data
wzi run untrusted.wzi --deny-all            # main's caps grant nothing
```

One mechanism (capability attenuation), driven from the CLI. Nothing in the language.

## Layer 4 — Manifests (computed, never promised)

`wzi capabilities` computes a package's full requirement set from the effect system —
it cannot lie, because it is derived, not declared:

```text
$ wzi add image-tools
image-tools 2.1 requires:
  fs.read      (was: fs.read in 2.0)
+ fs.write     NEW
+ process.spawn NEW
Approve? [y/N]
```

Supply-chain honesty as a computed artifact: a dependency update that gains authority is
*visible at install time*, before any code runs.

## Why this is the whole design

Each layer answers one question, and composes with the next: the compiler proves what a
program can do (effects) → the program controls what its parts may do (values) → the user
controls what the whole program may do (flags) → the ecosystem sees all of it (manifests).
No mechanism duplicates another; deleting any one reopens a hole. Unsafe/FFI code (a
far-future concern) is capability-gated too: `unsafe` blocks require the `caps.unsafe`
value, making their introduction conspicuous in review diffs.

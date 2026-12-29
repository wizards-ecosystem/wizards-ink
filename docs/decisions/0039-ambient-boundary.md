# ADR-0039: Ambient Authority Stops at a Package Boundary

- Status: accepted; capability representation completed by
  [ADR-0081](0081-opaque-types-seal-construction.md)
- Amended by: [ADR-0194](0194-ambient-is-checked-where-a-package-boundary-is.md) (the rule is implemented on the
  package boundary of G-073), [ADR-0246](0246-an-exported-conformance-is-an-authority-boundary.md)
  (exported conformance implementations cross the same boundary)
- Date: 2026-08-24
- Extends: [ADR-0009](0009-layered-authority.md), [ADR-0018](0018-research-pass-refinements.md)'s `ambient` effect

## Problem

[design/authority.md](../design/authority.md) makes the convenience API — `fs.read_text(path)`,
`print(...)` — sugar over an implicit capability carried by the distinguished `ambient`
effect, and defines cap-strict mode as "`ambient` is denied at this package/program
boundary." It never decided the **default**, and the default is the whole design.

The evidence that it matters is already in the repository. Every program in
`examples/v0.1/` and `examples/v0.2/` is written in the ambient style; `fn main(caps: Caps)`
appears only in `examples/future/`, in three programs that do not run. Layer 2 of the
authority model has full spec coverage and zero corpus representation.

If the pleasant way to write Wizzy stays the ambient way everywhere, `ambient` appears in
most derived manifests. A flag that appears in most manifests carries no information, and
the model degrades to the `--allow-all` failure mode that
[research/alignment.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/alignment.md) names as practitioner-rejection risk #2
— reached from inside the language rather than through user impatience.

## Decision

**Ambient authority is allowed inside a program and denied across a package boundary.**

- An application's own code — the package that provides `main` — may use the convenience
  API freely. Nothing about writing a Wizzy program changes.
- A `pub` item in a package that others import may not reach ambient authority. Doing so
  is `error[ambient-across-boundary]`, and it names the two ways out: thread a capability
  parameter, or declare `uses ambient` and accept what that says in the manifest.

```wzi
// an application — unchanged
fn main() uses fs.read, io {
    let text = fs.read_text("input.txt")
}

// a package — error[ambient-across-boundary]
pub fn load_config() -> Result<Config, ConfigError> uses fs.read {
    fs.read_text("config.wzi")     // reaches ambient authority
}

// the fix the compiler offers first
pub fn load_config(fs: FsRead) -> Result<Config, ConfigError> uses fs.read {
    fs.read_text("config.wzi")
}
```

- `ambient` remains an ordinary deniable effect, so `--deny ambient` still shrinks an
  application, and a package that declares it still runs. The default decides who has to
  say something, not what is possible.
- The rule is checked by the existing effect machinery. `ambient` is already an effect;
  this is a predicate on where it may appear, not a new analysis.

## Rationale

**Denied everywhere** was the other principled option and costs too much for what it
buys. Every program grows a `caps` parameter before it does anything, including the ones
that never leave the machine they run on, and the language's first impression becomes
ceremony in service of a threat that does not exist inside your own binary. Object
capability discipline is about code you did not write.

**Allowed everywhere** is the status quo and is the failure mode stated above.

The asymmetry is the shape the threat actually has. The security property people want
from capabilities is *the dependency cannot do what I did not hand it* — and a dependency
is exactly a package boundary. Inside a program the author holds all the authority
anyway; making them route it through parameters proves nothing to anyone. CHERI's
hybrid-mode lesson, already cited in [design/authority.md](../design/authority.md),
is the general form: convenient and strict code may coexist iff the boundary between them
is visible in the type system. Here the boundary is `pub`, and it already is.

It also fixes the corpus gap without rewriting the corpus. The examples stay ambient
because they are applications, and the first package written against this rule is
capability-passing because it has to be.

## Consequences

- `pub` gains a second meaning it did not have: it is the compatibility boundary
  ([ADR-0034](0034-effect-versioning.md)) and now the authority boundary. That is one
  boundary doing two jobs, which is the correct number.
- A capability-passing program is promoted into the running corpus when the v0.3
  capability runtime lands, and is held to the acceptance gate like every other example.
  Until then [`examples/future/capabilities.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/examples/future/capabilities.wzi) is the sketch.
- The standard library's outer ring ([ADR-0028](0028-stdlib-scope.md)) is written against
  this rule, so `std.http` takes its socket rather than reaching for one. That was already
  the design; this makes it the compiler's rule rather than the authors' discipline.
- `wzi capabilities` gains the distinction in its output: an `ambient` in an application
  is ordinary, an `ambient` declared by a dependency is the honest red flag the install
  diff renders.

## Revisit if

Real packages routinely declare `uses ambient` rather than thread capabilities. That is
evidence the capability surface is too painful to use — a problem in the attenuation API,
not in the default — and the answer is a superseding ADR naming the API that hurt.

**Amended 2026-11-09.** [ADR-0194](0194-ambient-is-checked-where-a-package-boundary-is.md) implements this
record on the package graph of [ADR-0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md):
`ambient` is a provenance in inferred summaries and a marker effect a `pub` item may declare as its ceiling.
The `--deny <effect>` flag mentioned above never existed; `--allow` and `--deny-all` select the grant, per
ADR-0187. The fix-it's `FsRead` parameter spelling is now `fs.Dir`, per ADR-0184.

# ADR-0194: `ambient` is checked where a package boundary is

- Status: accepted
- Amended on 2026-11-15 by [ADR-0205](0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md): `wzi fix` reports the `uses ambient` fix in a dependency with its owner and does not write it
- Amended on 2026-12-12 by [ADR-0237](0237-a-launch-is-derived-from-the-verified-image-it-runs.md):
  `ambient` remains a package-boundary declaration. A launch checks the ambient uses in the image, not the marker.
- Amended on 2026-12-28 by [ADR-0246](0246-an-exported-conformance-is-an-authority-boundary.md):
  an exported conformance implementation is a package-boundary callable.
- Date: 2026-11-09
- Extends: [ADR-0039](0039-ambient-boundary.md)
- Amends: [spec/13-effects.md](../spec/13-effects.md) (the sentence at lines 320 to 321 that calls the
  `ambient` effect "not implemented")

## Problem

[ADR-0039](0039-ambient-boundary.md) decided that `error[ambient-across-boundary]` guards a `pub` item in a
package others import, and named two ways out: "thread a capability parameter, or declare `uses ambient` and
accept what that says in the manifest." It also said `ambient` "remains an ordinary deniable effect". The
rule has never fired, because the compiler has no package boundary for it to stand on (G-073 supplies one).
Two words in the law now point different ways.

- [ADR-0080](0080-uses-projects-nominal-captures.md) lists `ambient` as a provenance on a ground origin
  ("whether authority was ambient, captured by the closure, or supplied through a parameter"), which is a
  fact in an inferred summary, not something an author writes.
- ADR-0039 and [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) treat it as a
  declarable effect: "An `ambient` declared by a dependency remains the diff's honest red flag." A declared
  effect needs a place in the registry; a provenance does not.

Two smaller defects ride along. [spec/13-effects.md](../spec/13-effects.md) line 320 still says the effect is
"not implemented", and ADR-0039's fix-it example spells the capability parameter `FsRead`, a type that no
longer names the design after ADR-0184 ("A capability is a value its minting module narrows from the root").

## Program

The rule on a two-package build. The dependency's `pub` item reaches ambient authority; the root only calls it.

```wzi no-parse
// package: config_lib, src/load.wzi
pub fn load_config() -> Result<Config, ConfigError> uses fs.read {
    fs.read_text("config.wzi")
}
```

```text
error[ambient-across-boundary]: `load_config` reaches ambient authority (fs.read_text)
  fix: take the capability:  pub fn load_config(dir: fs.Dir) -> Result<Config, ConfigError> uses fs.read
  fix: or declare it:        pub fn load_config() -> Result<Config, ConfigError> uses fs.read, ambient
```

The root package's own `fn main() uses fs.read, io` and any private callee stay exempt; `examples/v0.3/` programs
are applications and are unchanged.

## Decision

**`ambient` is both a provenance in inferred summaries and a marker effect a `pub` item may declare as its
ceiling, exactly as `inferred` and `declared` relate for every other effect.** The marker is registered as an
effect that no primitive carries, so only the author or the compiler's fix can introduce it into a clause. For
each `pub` function in a non-root package whose inferred summary has an `ambient` provenance origin and whose
declared ceiling lacks `ambient`, the compiler emits `error[ambient-across-boundary]`, which names the effect
reached and both fixes. The first fix is to take a capability parameter of the type the minting module
narrows to (for the filesystem `fs.Dir`, as ADR-0184 specifies), and it is offered as text; the second fix,
declaring `uses ambient`, is machine-applicable. Provenance propagates through private callees, so a `pub` item
that calls a private function that reaches ambient authority is covered. The root package and private items
are exempt. **`ambient` is nominal:** a caller of an item that declares it gains it in the caller's ground
set, so a root `main` that calls such an item needs `ambient` in its grant, restricted mode needs
`--allow ambient`, open mode grants it and `--deny-all` refuses it. That is the deniability ADR-0039
promised. `wzi capabilities` and the install diff
([ADR-0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md)) render a
dependency's declared `ambient` as the red flag.

## Rejected

- **Provenance only, no declarable effect.** It would remove the second way out that ADR-0039 promised and
  leave a package with no honest spelling for "this reaches the host directly", pushing authors toward
  threading a capability they did not want or hiding the reach. It also supersedes ADR-0039's text without new
  evidence.
- **Denying `ambient` everywhere.** ADR-0039 weighed it: every program grows a `caps` parameter before it does
  anything, to defend against code the author wrote. The boundary is where the threat is.
- **A new `unsafe`-style ceiling.** Another keyword to say what an effect label already says; it would carry
  a separate row in the manifest and the diff for no extra information.

## Interactions

- Memory: none.
- Effects: one registry entry (a marker) and one predicate on where it may appear, using the capture summary
  that already records provenance ([ADR-0080](0080-uses-projects-nominal-captures.md)). No new analysis.
- Authority: implements ADR-0039 on the package boundary of
  [ADR-0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md). Declaring `ambient` is a
  widened ceiling, so adding it is `clause-breaking{effect}`
  ([ADR-0193](0193-interface-queries-carry-every-public-clause.md)). The launch grant is
  [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md)'s; the mode flags are those of ADR-0187
  ("Host modes are launch flags and an audit is a run report"). The `--deny <effect>` flag that ADR-0039
  mentions never existed; `--allow` and `--deny-all` select the grant.
- Concurrency: none.
- Tooling: `wzi explain` and `wzi fix` carry the diagnostic and the fix; the diagnostics reference gains the
  code; the `ambient` sentence in spec/13 is replaced.
- Native and component boundaries: none.
- Self-hosting: none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md); nothing migrates
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). No program in the corpus is a non-root
package, so the new error fires on no existing example. At the Foundation Baseline the diagnostic and the
marker join the language level.

## Acceptance

New package fixtures and tests in `crates/wizc/tests/packages.rs`: a dependency `pub` fn reaching ambient
authority is refused with both fixes named; the same fn with `uses ambient` is accepted; a `pub` fn reaching
it through a private callee is refused; the root package and a private fn are exempt; [`crates/wizc/tests/fixits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/fixits.rs)
applies the `uses ambient` fix; a root `main` calling the declared item needs `ambient` in its grant, checked
by a launch test in [`crates/wzi/tests/launch.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wzi/tests/launch.rs) for `--allow ambient` accepted and `--deny-all` refused
(the refusal is the abnormal case).

## Rationale

The asymmetry in ADR-0039 stands: inside a program the author holds all authority, and across a package
boundary the importer is the one who has to be told. Making `ambient` a marker rather than a bare provenance
keeps that sentence true, because the importer can only be told what appears in a declared clause. CHERI's
hybrid mode, cited in [design/authority.md](../design/authority.md), is the general form: convenient and strict
code coexist iff the boundary between them is visible in the type system (`cited`). The fix-it names a
capability type from the minting module rather than a bespoke one, so the same spelling serves the error, the
manifest and the docs.

## Revisit if

Real packages routinely declare `uses ambient` instead of taking a capability; ADR-0039's trigger stands
unchanged, and the answer is a superseding record on the attenuation surface that hurt, not on this check.

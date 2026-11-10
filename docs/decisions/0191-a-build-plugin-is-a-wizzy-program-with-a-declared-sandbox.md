# ADR-0191: A build plugin is a Wizzy program with a declared sandbox

- Status: accepted
- Date: 2026-11-09
- Extends: [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)

## Problem

[ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) decided that a package has no
lifecycle scripts and that a build plugin "declares its exact inputs, outputs, environment, tools, network
access, native compiler access, and determinism class", runs "in a capability-restricted sandbox" and is
cached "under a key over every input and every toolchain identity". It named no declaration syntax, no
execution model and no rule for what happens when a plugin is cancelled halfway. Three constraints bear on
the answer.

- The sandbox is the language's own restricted mode, and the path scope that would confine a plugin to its
  inputs and a staging directory needs scoped `fs` capabilities, which ADR-0184 ("A capability is a value its
  minting module narrows from the root") delivers in M2-S2. G-075 would otherwise either wait for that stage
  or claim a confinement the runtime does not yet have, and
  [design/authority.md](../design/authority.md) says a scoped grant "is refused rather than widened".
- A declared tool is an external child. It inherits host authority, which the capability-runtime threat model
  records as C12, so a sandbox sentence that omits it would overclaim.
- A plugin killed mid-write must not leave a partial output that a later build mistakes for a result (the
  threat model's C20).

## Program

A consumer's build step and the plugin package that serves it. The plugin is an ordinary Wizzy package
whose entry is `fn main(caps: Caps)`; these are the three acceptance plugins' shape, with schema generation
landing first.

```toml
[build.schema]
plugin = "wizzy_schema"
inputs = ["schema/*.json"]
outputs = ["src/generated/records.wzi"]
```

```toml
[plugin]
entry = "main"
reads = "inputs"
writes = "outputs"
environment = []
tools = []
network = false
native_compiler = false
determinism = "reproducible"
```

```wzi no-parse
import std.fs

pub fn main(caps: Caps) uses fs.read, fs.write {
    let schema = fs.read_text(caps.fs, "schema/orders.json")
    fs.write_text(caps.fs, "src/generated/records.wzi", render(schema))
}
```

## Decision

**A build plugin is a Wizzy package whose entry is `fn main(caps: Caps)`, run by `wzi` on the VM under
restricted mode with exactly the allowance its `[plugin]` declaration implies.** The declaration is a closed
table (`entry`, `reads = "inputs"`, `writes = "outputs"`, `environment`, `tools`, `network`,
`native_compiler`, `determinism = reproducible | tool_dependent`) in the plugin's package file, and a
`[build.<step>]` table in the consumer names the plugin, its `inputs` and its `outputs`. A `[plugin]` table in a
package that no step names, or a step-table in a dependency, is rejected and never ignored. The allowance is
derived: `fs.read` and `fs.write` always, `env` when `environment` is nonempty, `process` when `tools` is
nonempty, and `net` when `network` is true, and only once `net` exists in M2; it is enforced by the existing
`Allowance::parse` and `Launch::authorize` before `main`, so a plugin that needs more is refused at launch with
a diagnostic that names the missing effect. **Path scope is staged:** at effect granularity until the scoped
`fs` capabilities of ADR-0184 exist, and at path granularity (inputs only, the staging directory only) after,
and the diagnostic for a plugin that asks for a path says which stage the build is in. Outputs are written to a
fresh staging directory; a file not declared in `outputs` is `error[undeclared-output]` and the stage is
discarded; cancellation, a nonzero exit or a panic discards the stage, so no partial product becomes a cache
entry. A verified output set moves to `.wzi/cache/build/<key>/` where `key = sha256(plugin tree, inputs digest,
tool sha256s, environment values, toolchain digest)`. A `reproducible` plugin is verified by running twice
under `wzi audit --trust` and recording the output digest, and a second digest that differs is
`error[nonreproducible-plugin]`; `tool_dependent` records the tools' digests in the trust row instead. **A
declared tool is an external child that inherits host authority;** the trust row pins its sha256 and nothing
else confines it, and the documentation says so in those words. There is no lifecycle-script key, and a
`scripts` key is `error[unknown-package-field]`.

## Rejected

- **Waiting for scoped `fs` before shipping G-075.** It delays the only build-time mechanism by a whole stage
  for a guarantee that the diagnostic can state honestly now. Effect granularity is a strictly weaker
  sandbox, and saying so beside the claim is the repo's rule for caveats.
- **An OS sandbox (Landlock, seccomp, Seatbelt, AppContainer) in M2.** It is the right outer wall for a tool
  child and is recorded as the later placement. It differs on every host, knows nothing about what the
  plugin was declared to do, and would be the whole story in ADR-0129's rejected sense.
- **A plugin in another language or a host process.** It would need its own declaration of what it can do, and
  nothing could check it. A Wizzy plugin's authority is derived by the same effect analysis as any program.
- **Trust by plugin name or version.** A name resolves to different bytes across registries; the trust row
  binds the artifact, the inputs and the tools by digest.

## Interactions

- Memory: none.
- Effects: the allowance is a set of ordinary effects; tools map to `process`, not to `proc`, which stays
  termination ([ADR-0083](0083-one-runtime-driver.md)). A plugin whose body exercises more than it declared
  fails the launch check.
- Authority: restricted mode is [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)'s
  third mode and never an OS boundary; path scope depends on ADR-0184, and the trust row is the hard line of
  [ADR-0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md).
- Concurrency: a step runs as one task tree on the VM; cancellation discards the stage as above.
- Tooling: `wzi audit --trust` runs the steps and writes `[[trust]]` rows; the build cache is under `.wzi/`;
  `wzi capabilities` reports the plugin's derived authority beside its declaration.
- Native and component boundaries: `native_compiler` is a declared field, and a native library build is a
  step whose output the lock records with its [ADR-0128](0128-there-are-two-foreign-boundaries.md) evidence
  class. A tool or compiler child is outside the language's confinement, and the record says so.
- Self-hosting: the seed toolchain's digest is part of the key, as ADR-0129 requires, and the fixed-point
  build declares its inputs the way a plugin does.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md); nothing migrates
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). At the Foundation Baseline the plugin
declaration joins the language level ([ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)).

## Acceptance

`crates/wzi/tests/plugins.rs`: the schema-generation plugin produces its output; an undeclared output
discards the stage; a cancelled and a nonzero-exit plugin leave no cache entry (abnormal exits); a plugin
reaching for an undeclared effect is refused at launch; a non-reproducible plugin fails the double run; the
cache key changes with each input in its definition. The binding-generation and native-library plugins join
when G-077 lands, tracked in G-075's acceptance, and the path-scope tests join when ADR-0184's scoped `fs`
lands. G-075 depends on M2-S2 and G-077 in the roadmap.

## Rationale

WASI's machine-derived import list is the model ADR-0129 cites for the declaration, and Wizzy has a stronger
version of it: the plugin's real authority is computed by the same analysis that checks every program, so
the declaration is a ceiling the compiler enforces, not a promise to a reviewer. Staging and whole-set
discard follow from a cache that is addressed by its inputs: an entry exists only if the whole set was
verified. Naming the tool gap in the record, instead of a sandbox sentence that covers it, follows the
threat model's own rule: report inability before handing authority over. Landlock, seccomp, Seatbelt and
LPAC AppContainer remain the later placement for confining children (`cited`).

## Revisit if

Staged enforcement ships and stays at effect granularity because scoped `fs` slips, or tool children turn
out to be the common case rather than the exception; the second is evidence to bring an OS wall into M3 as
its own record.

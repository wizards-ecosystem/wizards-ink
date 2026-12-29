# Authority and capabilities

Authority is what code is permitted to access or cause: the filesystem, the network, the
clock, another process.

Wizzy's design gives that question four layers, each answering one part of it: the
compiler derives what code can do, a running program controls what its parts may do by
handing them capability values, the launch command controls what the whole program may
do, and package metadata is computed from all of it rather than written. All four
are built, and capability values and launch grants are enforced inside the process.

Decision: [ADR-0009](../decisions/0009-layered-authority.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) after the research pass
([research/authority.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/authority.md)), and reconciled by
[ADR-0080](../decisions/0080-uses-projects-nominal-captures.md),
[ADR-0081](../decisions/0081-opaque-types-seal-construction.md),
[ADR-0083](../decisions/0083-one-runtime-driver.md), and
[ADR-0123](../decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md).

The compiler builds nominal capture summaries, whole-effect launch checks, capability
reporting, opaque representation boundaries, the unified production/simulation/replay
driver, and the **root capability handed to `main`**, narrowed by the module functions that
own `fs.Dir`, `env.Vars`, `time.Clock`, `random.Source`, `io.Console` and `net.Host`, with scoped
grants for `fs`, `env`, `process` and `net`. `wzi audit` reports
the facts of each locked package ([chapter 14](../spec/14-packages.md#the-install-diff)), and `--audit`
reports what one run exercised ([chapter 15](../spec/15-foreign-boundaries.md#evidence)).

The [capability-runtime threat model](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/capability-runtime-threat-model-2026-10-07.md)
and [paired fixture contracts](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/capability-runtime-adversarial-fixtures-2026-10-07.md)
map twenty threats to their enforcers and limits. Launch, data-boundary and cleanup controls,
target confinement, delegation and revocation are `tested` on Linux
(`crates/wizc/tests/capability_threats.rs`, `crates/wzi/tests/cli.rs`), and the two foreign
boundaries are `tested` for what they claim (`crates/wizc/tests/native_binding.rs`,
`crates/wizc/tests/component.rs`); what native code does once called stays an explicit trust
obligation.

Each layer has one job. The [authority study](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/authority.md) records the
object-capability and capture-checking research behind their composition:

```text
compile time   SUMMARIES    what code CAN do          (derived by the compiler)
run time       CAPABILITIES what code MAY do          (authority = holding a value)
launch time    FLAGS        whole-program grant       (checked before entry)
install time   MANIFESTS    computed evidence         (derived from effects, never written)
```

## Layer 1: capture summaries (compile time)

The compiler derives the nominal authority and behavior summary in
[effects.md](effects.md). `uses` is only its authority projection. This makes behavior
auditable; it does not, by itself, stop anything.

## Layer 2: capabilities are plain values (run time)

Authority is **possession of an unforgeable value**. The root of that possession is built:
`fn main(caps: Caps)` receives a compiler-owned `pub opaque` value that no expression in
the language can construct, minted by the launch that authorized the run and passed through
ordinary parameter machinery on the bytecode VM and in native execution.
What it stands for is fixed by
[ADR-0123](../decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md) and
stated in [spec/09](../spec/09-modules.md).

Narrowing is built for `fs`, `env`, `time`, `random`, `io`, `process` and `net`. `fn main()` remains valid and unchanged, and the ambient forms
(`fs.read_text(path)`) stay the convenience mode. A capability-taking primitive takes the
narrowed value
([ADR-0184](../decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md)):

```wzi no-parse
fn main(caps: Caps) uses io, fs.read {
    // caps is the root capability, injected by the runtime, the ONLY source of authority
    let data_dir = fs.read_only(caps, "./data").unwrap()    // attenuate: narrower authority

    run_plugin(plugin, data_dir)    // the plugin can read ./data and do NOTHING else:
                                    // no other authority value exists in its world
}
```

- Capabilities are `pub opaque` values, passed as arguments and narrowed by ordinary
  functions and methods. Code you did not hand authority to has none. The defining module
  alone can see their representation or constructors; this is the general abstraction
  rule from ADR-0081, not a runtime-only exception.
- **Convenience mode is an effect, not a hidden global.** The friendly free functions
  (`fs.read_text(path)`) are sugar over an implicit capability parameter carried by the
  distinguished **`ambient` effect**. Cap-strict mode is "`ambient` is denied at
  this package/program boundary", checked by the ordinary effect system. One stdlib,
  no second API; a dependency that leans on ambient authority shows `ambient` in its
  derived manifest, which the install diff renders as a red flag. This avoids shipping two
  standard libraries, one ambient and one strict. As in CHERI's hybrid mode (`cited` in
  [research/authority.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/authority.md)), convenient and strict code may coexist
  iff the boundary is visible in the type system. A dependency's exported function that reaches
  ambient authority without declaring `ambient` is refused (`ambient-across-boundary`).
  An implementation of a public interface for a public type is exported through the
  conformance ([ADR-0246](../decisions/0246-an-exported-conformance-is-an-authority-boundary.md)).
- This is the object-capability discipline: no ambient authority (or ambient as a
  declared effect), and attenuation by construction. It is what would let a third-party
  package, a plugin, or generated code run with only the authority it was handed.
- Capabilities have **`Copy` by default**, because unforgeability rather than linearity is
  the security property. A capability is `resource`-typed
  ([resources.md](resources.md)) only when authority is fused with protocol state or
  aliasing is itself the hazard: `DbTransaction`, one-shot tokens, exclusive locks,
  revocation handles. Rule of thumb: linear when using it twice (or silently dropping
  it) is a bug. Attenuators on resource capabilities borrow, never consume.

## Layer 3: launch flags

The host traces the verified program from the entry to the host operations and
native bindings it can reach. Launch flags must cover those operations. The root
that `main` receives holds only the effects that walk found, with any bounds from
the flags ([ADR-0237](../decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)).

```bash
wzi run app.wzi --allow io --allow fs.read
wzi run untrusted.wzi --deny-all            # refused if main needs any authority
```

A refused launch names what is missing, and the program does not start:

```text
error: this program uses io, which you did not allow
  = help: add --allow io, or drop the flags for an open launch
```

A grant is a namespace, so `--allow fs` covers both halves of it. The check happens
before `main` runs. Receiving a `Caps` adds no effect. A source declaration can
describe a wider set of effects than the compiled code reaches.

An `opaque-native` binding has full host authority whatever its contract's `uses` row
says, and a `trusted-native` binding's row is written by the binding's author and trusted, not
enforced. A restricted launch refuses a program that reaches a binding of either class unless
`--allow native:<module>.<binding>` names it, refuses a `native:` grant that names no binding the
program reaches, and prints `warning[unconfined-native]`, naming the class, before `main` for each
binding it grants ([ADR-0208](../decisions/0208-two-corrections-close-the-claims-audit.md),
[ADR-0212](../decisions/0212-a-restricted-launch-names-every-native-binding-it-runs.md)). A library's
initializers are native code too, so a launch loads the library of a binding only when the entry reaches
it and, when restricted, a flag names it; a binding nothing reaches loads nothing in any mode, and a
symbol binds only if its own verified library defines it
([ADR-0223](../decisions/0223-eight-corrections-close-the-security-audit.md)). A reach
counts wherever it is written: a constant or a default argument reaches every function it holds,
so naming one carries that function's evidence and ambient uses into the reader. This is not an OS sandbox. A scoped grant
(`--allow fs.read:./data`) bounds the narrowing the root allows; one for an effect that has
no target form is **refused with a message** rather than silently widened. A `net` target
is a host and an optional port (`--allow net.connect:api.example.com:443`), checked when
`net.host` narrows the root and again at every resolved address and the connected peer.
For a name, only an explicit grant such as `--allow net.connect:private@database:5432`
admits a private or loopback answer. That grant covers just the named service and port
([ADR-0259](../decisions/0259-a-private-name-grant-admits-its-resolved-addresses.md)).

The same flags gate `wzi test` and `wzi repl`. The host checks the combined
requirements of the selected tests before running the first one. A REPL checks
each new entry against the session's grants before executing it.

A flag is a filter, never a shape: `--allow fs` on a program that reads grants `fs.read`
and leaves no `fs` for a later `fs.write` to be derived from, and running with no flags is
a launch like any other rather than an absent one.

**Host modes are the flags, and an audit is a report.** A launch is *open* with no `--allow`
and no `--deny-all`, and *restricted* with any of them, whole-effect or scoped; there is no
`--deny <effect>`, since `--allow` and `--deny-all` already select between refusal and one
canonical grant
([ADR-0187](../decisions/0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md)).
`--audit <path>` composes with either mode on `wzi run`, `wzi test` and `wzi repl`. It wraps
the driver in one that records each admission and writes `AuditReport { mode, root, events,
summary, static }` to a new file when the run ends, normally or by panic, `exit`, a resource
limit or cancellation. `root` is what the launch minted, `static` is the manifest of layer 4
for the same program, and an event is one of `minted`, `attenuated`, `delegated`, `received`,
`revoked`, `exercised` or `denied`, carrying the effect, capability, operation, module, the
boundary it happened at (`package` or `task` today) and the `enforcer` that held the line; a foreign
reach adds its `evidence` class, and the summary lists the `opaque-native` bindings the root's `[audit]` table does not
acknowledge. A
`denied` event carries ADR-0184's `Denial`. The report type lives in `wizc::authority`, so any
surface shares its shape. An audit changes what is observed and never what is permitted.

A scoped grant is `--allow fs.read:./data` (or `fs.write:`, `fs:`, `env:NAME[,NAME]`); an
effect with nothing to narrow (`io`, `time`, `random`, `proc`, `secrets`) takes no target (`process` takes an executable) and
a target on one is refused. The launch stores the bound as text on the root entry and
touches no host state; `fs.read_only(caps, path)` is `Denied` for a path outside the bound,
and the first narrowing opens the bound once and the requested path through it. The run keeps
that handle, so a later narrowing never resolves the bound's name again. A scoped grant
bounds a capability and nothing else: a program that reaches the same effect through an
ambient form (`fs.read_text(path)`, `env.var(name)`), in `main`, in a function it calls, in a
callback, in a function a constant or a default argument holds, or in a test block, is refused before it runs, naming the ambient use and the flag. One
attenuation semantics, one scope syntax, one error shape ("the capability you hold does not
include X; it holds Y"), two entry points. `caps.with` and `caps.fs.read_only` left the
design ([ADR-0184](../decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md)).

**The path a narrowed grant takes, and what enforces each step.** The guarantee M2 is
built for runs from the entry grant to the primitive, and each step has a different
enforcer: the root the launch materializes (ADR-0123: the compiler's ground-effect check
and the host's preflight); attenuation and explicit delegation (`fs.read_only(caps, path)`, `delegate`, and
delegation visible where authority is audited under
[ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md); a language
check); a stored abstraction such as a callback that captures the narrowed value (the
effect rows of G-047, which keep the authority an invocation may exercise apart from the
authority the callable retains, and a callable whose type has no `uses` holds no capability under
[ADR-0211](../decisions/0211-a-function-type-with-no-uses-holds-no-capability.md);
a language check); a task or package boundary
(`Transfer` for an exclusive capability, `ambient-across-boundary` under
[ADR-0039](../decisions/0039-ambient-boundary.md), and the host modes of
[ADR-0129](../decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md);
language checks and host enforcement); and the capability-taking primitive itself, which
refuses without the value (FD-11 in [interactions.md](interactions.md); host
enforcement). Beyond the last step, a Wasm component is isolated by the component
runtime, trusted native code is trusted and never proved, and an opaque native reach is
full-authority-equivalent. A root grant and a launch allow-list are the first step only;
the end-to-end program that walks every step, in open mode and in restricted mode, with
its permit, deny, cancellation and cleanup cases, is the M2 integration witness, stage
M2-S5 of the [M2 delivery stages](../../ROADMAP.md#m2-delivery-stages), which follows
the primitives G-070 and G-134 deliver in their own stages. Its attenuation half is
`evals/package-interop/narrowed`: a registry package receives a read-only directory and one
host and port, both revocable, and `crates/wzi/tests/cli.rs` runs it in both modes.

## Layer 4: manifests (computed, never promised)

`wzi capabilities [file]` reports inferred requirements and source-located declarations
for the current checked program. This report is `implemented`, and so is the
install diff over installed packages' manifests ([chapter 14](../spec/14-packages.md#the-install-diff)). `--json` exposes the same completed
report as the human output; the human report leaves out a category with no declarations,
as a program with no `pub` functions or no tests has.

| Category | Inferred requirements | Declarations |
| --- | --- | --- |
| `program` | Ground authority inferred for the resolved `main` | That entry function, when present |
| `package` | Union of ground authority from all public functions in the checked source set outside the prelude and standard modules | Every such function, including authority-free functions |
| `tests` | Union of ground authority from actual test blocks | Every test block, including authority-free tests |

Each category has `inferred` and `declarations` fields. Each declaration records its
`module`, `name`, `declared_at` location and the shared `callable` facts described in
[tooling.md](tooling.md#callable-facts-in-queries-and-editors). Function locations cover
their names; test locations cover their full blocks. Separate overloads retain separate
locations. `package` describes the loaded source set, not an installed package or a
promise that every public function runs from `main`.

Declared ceilings remain attached to individual declarations. They are never merged
into inferred requirements or into a category-wide ceiling. Forwarded callable authority
and generic cleanup positions remain separate facts, so middleware does not acquire an
ambient requirement for whatever its caller supplies. A requirement's `reached_by` names
come from loaded public-function summaries for both `program` and `package`, and from
actual test summaries for `tests`. They do not describe the entry function's call paths.
A private `main` can have an inferred requirement with no `reached_by` names when no
public function carries that authority. Each requirement also says whether it is equivalent
to holding every authority (`full_authority`, as `process` is) and whether it is the `ambient`
effect, reaching the host without a capability (`ambient`); the human report flags both.

A declaration with `unknown: true` reports known lower bounds. The top-level `unsound`
reason identifies an incomplete manifest, which the CLI prints with a failing exit
status. A wrong `uses` clause or an import mark with exact recovery does not, by itself,
erase complete inference. Compiler-budget, cancellation, allocation and invalidation
failures use the existing typed operation outcomes; the command publishes no partial
manifest after those refusals. Loading, analysis, aggregation, rendering and retirement
share one compiler request.

The implemented [authority-transition comparison](tooling.md#comparing-authority-before-an-edit)
shows how one selected function's authority changes under an unpublished candidate edit.
It distinguishes increased exercise inside public headroom from an expanded public
bound, preserving nominal owners, capture facts and uncertainty. Its fixed-import and
fixed-header comparison is not an installed-package manifest diff or an approval for
an upgrade. Those package boundaries still require the system described below.

Observed attenuation is recorded by the audit report (`--audit`), not by the manifest, which
reads effects, not the narrowing a run performed. Installed
package manifests are designed to consume this analysis and the package initialization
effects. Their derivation rule is recorded in
[research/authority.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/authority.md):

**Categories are conservative by construction.** A package's categories are the union
of its *ground effects* (effects of its public API and init code, with effect variables
excluded, so a `retry(f)` middleware does not absorb its callers' effects).

**Scopes are best-effort, with a committed path to soundness.** Capability values
[attenuate the root](#layer-2-capabilities-are-plain-values-run-time) and
[scoped grants](#layer-3-launch-flags) bound it, but the static manifest records no scope. The
proposed first analysis recovers scopes by
constant-propagating literal arguments to attenuation calls
(`net.host(caps, "api.example.com")`) and labels them observed attenuations,
best-effort and never sound. Since effects are capability capture sets at the core
([ADR-0023](../decisions/0023-theory-first.md), [effects.md](effects.md)), capture
tracking can graduate scopes to soundness-backed claims: the future manifest-soundness
theorem in [formal.md](formal.md).

**Escape hatches are top-of-lattice.** Anything reaching `process` (spawning), `opaque-native` code
([ADR-0197](../decisions/0197-evidence-is-a-set-a-wrapper-cannot-shrink.md)), or dynamic code loading
reports as **⊤ full-authority-equivalent**, never as a peer of
`fs.read`; the NDSS 2025 Deno study (`cited` in
[research/authority.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/authority.md)) found that gap in Deno's permissions.
Silencing it in the diff requires an explicit acknowledgment row (`wzi audit --acknowledge`).
`wzi capabilities` marks a `process` requirement "full-authority equivalent" and lists an
`opaque-native` reach as `opaque-native (full-authority equivalent)` with the bindings reached.

The install-time diff reads the package system of
[chapter 14](../spec/14-packages.md) and writes the lockfile.

Approval is **diff-based, never list-based**: Android users grant about 84% of permission
requests and rarely read them (`cited` in [research/authority.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/authority.md)),
so `wzi add` and `wzi update` show what changed rather than the whole list. The install diff has six
facts per package (declared ceilings, inferred exercise, native evidence classes, build steps, provenance and
artifact identity), three dispositions and one hard line
([ADR-0190](../decisions/0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md),
[chapter 14](../spec/14-packages.md#the-install-diff)). For a project whose `[policy]` sets
`inferred = "deny"`, a first install of a package that exercises `fs.write` reads:

```text
$ wzi add image_tools
image_tools 2.1.0 (new)  required by: inventory -> image_tools
  declared   +fs.write
  inferred   +fs.write  DENY
  native     none
  build      none
  provenance +registry main  WARN
  artifacts  +tree 91be...07
unchanged permissions never imply benign behavior
error: policy-denied: a `deny` policy refuses these changes until each is acknowledged; to accept one, run:
  wzi audit --acknowledge image_tools@2.1.0 inferred 7d2c...e0
```

A first install shows the full set once and an upgrade shows only deltas. `allow` applies a change, `warn`
shows it and goes on, and `deny` refuses it until an acknowledgment row in the lockfile matches the digest of
the fact, so a changed fact needs a new acknowledgment. A narrowing is always `allow`. The default is `warn`
for facts 1 to 3 and 5 and `allow` for artifacts; `deny` is a project's choice, and under the `deny` policy a
CI step fails on any change without a matching row. A prompt appears only when stdin is a terminal and
`--non-interactive` is absent; otherwise the command exits 1 and lists the exact commands, so the acceptance
is a reviewed line in the repository and CI never prompts. The diff informs and never replaces the launch
grant: an `allow` does not widen a restricted run. Build-time code has no policy key and needs a trust row
(ADR-0129).

## How the four layers compose

Each layer answers one question and feeds the next: the compiler derives what a program
can do (effects), the program controls what its parts may do (capability values), the
user controls what the whole program may do (launch flags), and the ecosystem sees all of
it (manifests). The first and third are built; the second and fourth are built only as far as
this page's opening states.
Foreign code is not an escape hatch from the design:
[ADR-0128](../decisions/0128-there-are-two-foreign-boundaries.md) gives Wizzy exactly two
foreign boundaries, a capability-enforced Wasm component and a generated, contract-checked
native C-ABI binding, and every foreign reach carries one of four evidence classes
(`checked`, `component-enforced`, `trusted-native`, `opaque-native`) on every surface that
reports authority, with `opaque-native` reported as full-authority-equivalent. A `binding`'s class is its header's `trust`, and a wrapper carries it to every caller. `unsafe`
and `extern` stay shut and there is no `caps.unsafe`, because ordinary source never
manipulates raw pointers. How a conventional host runs a program by default, and what a
package may do at build time, is
[ADR-0129](../decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md):
open by default with first-class audit and restricted modes, and sealed builds with
declared plugins in place of lifecycle scripts. Both boundaries and the three modes are held with
M2 ([declaration](../declarations/m2.md)).

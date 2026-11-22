# ADR-0190: The install diff has six facts, three dispositions and one hard line

- Status: accepted
- Date: 2026-11-09
- Amended by: [ADR-0223](0223-eight-corrections-close-the-security-audit.md) (loading a lock recomputes the facts its sources determine and refuses rows nothing accounts for)
- Extends: [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)
- Amends: [design/authority.md](../design/authority.md) layer 4 (the install sentence at lines 253 to 255)

## Problem

[ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) decided that an install shows a
diff over six facts, that a policy selects `allow`, `warn` or `deny` per fact, and that build-time code needs
a recorded trust entry. It left the mechanics to G-074: where the policy lives, what a fact digest is, what
an acknowledgment binds, and what a CI run does when it meets a `deny`. Three documents still disagree about
the default (contradiction C6).

- [design/authority.md](../design/authority.md) lines 253 to 255: "acknowledgments are recorded in the
  lockfile, and CI fails on unacknowledged deltas". Stated flatly, it is the `deny` policy presented as the
  only rule.
- [launch/readiness.md](../launch/readiness.md) lines 236 to 237: "denial is the default when requested
  authority exceeds it". That is a default of `deny`, the reverse of ADR-0129 line 132, where `warn` "is the
  default for runtime authority expansion".
- The same document's layer 4 draws `Approve? [y/N]` (line 250) as if every install asks.

Policy location (C7) is closed by [ADR-0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md):
a root-only `[policy]` table in `wzi.toml`. G-074 depended on "G-053, G-072" only (C22), though its
transitive attribution and acknowledgment rows need the lock; that edge is G-073, and this record assumes
it. The readiness sentence is the owner's to reword; this record states what is law.

## Program

The policy table and the lock rows it produces, for a project whose first install pulls in a package that
declares `fs.write`:

```toml
[policy]
declared = "warn"
inferred = "deny"
native = "warn"
provenance = "warn"
artifacts = "allow"
```

```text
$ wzi add image_tools
image_tools 2.1.0 (new)  required by: inventory -> image_tools
  inferred   fs.write                         DENY
  native     none
  build      none
  provenance main registry, publisher key 3f9a...c1
  artifact   tree 91be...07
error: policy denies inferred expansion
  wzi audit --acknowledge image_tools@2.1.0 inferred 7d2c...e0   (run it to accept)
```

```toml
[[acknowledgment]]
package = "image_tools"
version = "2.1.0"
fact = "inferred"
digest = "7d2c...e0"
```

## Decision

**An install or update is one query, `package_diff(lock_before, graph_after)`, over six facts, and one
policy table decides what each does.** The facts are: (1) declared ceilings, the `pub` `uses` clauses;
(2) inferred exercise, the authority manifest's package category per package; (3) native evidence classes;
(4) build steps; (5) provenance; (6) artifact identity. Attribution names the path from the direct
dependency. A first install shows the full set and an upgrade shows deltas. A narrowing is always `allow`.
The disposition per fact is `allow` (apply and record), `warn` (display, record, continue) or `deny`
(refuse until an `[[acknowledgment]]` row `(package, version, fact, digest)` matches the digest of the
fact's current delta, so a changed fact needs a new acknowledgment). **The default is `warn` for facts 1
to 4 and `allow` for artifacts; `warn` is the law, and `deny` is a project's choice.** Under the `deny` policy
a CI step fails; this is the sentence layer 4 of `design/authority.md` now says. **The hard line:** code that
runs during a build (a plugin, a native compiler invocation, a declared tool) has no policy key. It needs a
`[[trust]]` row `(step, plugin, artifact, inputs, tools, outputs)` and is refused as `error[missing-trust]`
without it, as ADR-0129 requires. A prompt appears only when stdin is a terminal and `--non-interactive` is
absent; otherwise the command exits 1 and lists the exact `wzi audit --acknowledge` and `--trust` commands
that would accept the change. No environment variable changes this, and CI never prompts. Only `wzi add`,
`wzi update` and `wzi audit --acknowledge` or `--trust` write the lock, each by replacing it whole, so an
interrupted write leaves the old lock. An update whose diff is empty is displayed as such, and
"unchanged permissions never imply benign behavior" stays in the output beside facts 5 and 6.

## Rejected

- **`deny` as the default.** It trains the click-through reflex that makes every later acknowledgment
  worthless, which ADR-0129 rejected for launch and rejects here for install. The Flix result below argues
  that a project may choose `deny`, and this record keeps that choice per project, not a changed default.
- **Per-package allow-lists in the policy.** Two sources for one fact (a table and an acknowledgment) can
  disagree. An acknowledgment row bound to a fact digest is the only exception, and it is invalidated by the
  change it covers.
- **An environment variable or a `--yes` flag for CI.** It is a global bypass that ships in someone's CI
  template. A listing of the exact commands keeps the acceptance a reviewed line in the repository.
- **A policy key for build-time code.** Allowing `warn` on code that has already run is theater; ADR-0129 says
  neither disposition applies, so a key would be inert configuration.

## Interactions

- Memory: none.
- Effects: facts 1 and 2 are the declared and inferred rows that `wzi effects` already shows side by side
  ([ADR-0080](0080-uses-projects-nominal-captures.md) keeps them apart); fact 2 includes `ambient` as the
  honest red flag ([ADR-0194](0194-ambient-is-checked-where-a-package-boundary-is.md)).
- Authority: this record is layer 4 of the model in [ADR-0009](0009-layered-authority.md): derived manifests
  rendered as diffs. The diff informs and never replaces the launch grant, so an `allow` row does not widen a
  restricted run.
- Concurrency: none.
- Tooling: `wzi add`, `wzi update` and `wzi audit` render and record; `--json` serves the same query through
  the catalogue to `serve` and MCP. Output is stable across hosts and across runs of one lock, and a build
  plugin's trust row also pins the sha256 of every declared tool
  ([ADR-0191](0191-a-build-plugin-is-a-wizzy-program-with-a-declared-sandbox.md)).
- Native and component boundaries: fact 3 renders each native artifact under its
  [ADR-0128](0128-there-are-two-foreign-boundaries.md) evidence class, and an `opaque-native` artifact as
  full-authority-equivalent, never as a peer of `fs.read`.
- Self-hosting: none beyond [ADR-0189](0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md).

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md); no pinned project exists and
[ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) applies. At the Foundation Baseline the policy
vocabulary (`allow`, `warn`, `deny`) and the trust-row requirement join the language level
([ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)).

## Acceptance

`crates/wzi/tests/package_diff.rs`: each policy on each fact; no terminal and `--non-interactive` give
identical output and exit status; three-deep attribution names the direct dependency; first install shows the
full set and an upgrade shows deltas; a changed fact invalidates its acknowledgment; an interrupted
acknowledgment write leaves no half lock (abnormal exit); a plugin without a trust row is refused. The
corrected sentence in `design/authority.md` is checked by the docs tests ([`crates/wizc/tests/links.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/links.rs)).

## Rationale

The install is not the launch. A dependency that gains `fs.write` is refused at launch in restricted mode and
granted in open mode, so the decision is made where the authority is exercised, and the diff is how the
reader learns of it first. Making acknowledgment a row bound to a fact digest keeps approval scoped and
reviewable, and a CI that lists commands rather than prompting keeps the approval in version control. The
Flix effect-lock result ([Fighting Supply-Chain Attacks with Effect Systems, OOPSLA 2026](https://2026.splashcon.org/details/oopsla-2026/120/Fighting-Supply-Chain-Attacks-with-Effect-Systems))
reports that an install-side effect lock would likely have stopped 48 of 51 studied attacks (`cited`). That
supports a project choosing `deny`, which this design makes one line, and it does not argue for changing a
default whose reasoning (ADR-0129) is unchanged. The TanStack compromise of 2026-05-11 shipped valid SLSA L3
provenance from a poisoned workflow, which is why facts 5 and 6 sit beside the authority facts and no fact is
presented as a verdict.

## Revisit if

Projects overwhelmingly set `deny` on inferred expansion, or acknowledgments are blanket-accepted by script;
the first is evidence for a superseding record that changes the default, the second that acknowledgment needs
a reviewer identity this record does not carry.

**Amended 2026-11-21.** Loading a lock recomputes the `native`, `components` and `plugins` facts from the verified sources and package files and refuses a row that disagrees as `lockfile-stale`, and refuses a `[[trust]]` row, with its `[[library]]` rows, for a step the root does not declare ([ADR-0223](0223-eight-corrections-close-the-security-audit.md)).

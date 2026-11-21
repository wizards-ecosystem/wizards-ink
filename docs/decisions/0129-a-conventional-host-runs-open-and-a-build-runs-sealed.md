# ADR-0129: A conventional host runs open and a build runs sealed

- Status: accepted
- Amended by: [ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md) (a restricted launch that grants `process` warns before `main`), [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) (restricted mode is any launch naming grants), [ADR-0208](0208-two-corrections-close-the-claims-audit.md) (a restricted launch runs opaque native code only when a flag names its binding)
- Date: 2026-09-04
- Extends: [ADR-0009](0009-layered-authority.md),
  [ADR-0039](0039-ambient-boundary.md),
  [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md),
  [design/authority.md](../design/authority.md) layers 3 and 4

## Problem

The authority model has one job per layer ([ADR-0009](0009-layered-authority.md)): the
compiler derives what code can exercise, capability values say what an execution may
exercise, launch flags shrink the root, and manifests are "shown as approval diffs at
install". [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md) fixed what the
root contains. Neither record decides the two questions a person meets first: what a
program is allowed to do when it is run with no flags at all, and what a dependency is
allowed to do before any program of theirs has been launched.

Both questions have partial answers scattered across law and design, and the partial
answers pull in different directions.

- [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md) says that "No flags
  produce the exact authority the checked entry requires, and nothing more", and
  [design/authority.md](../design/authority.md) lines 115 to 116 say "running with no flags is a
  launch like any other rather than an absent one". That is an open default: the checked
  need is granted without ceremony. Nothing names it as a mode, so nothing says whether a
  deployment that wants less is using a different mode or a bug.
- The same document's layer 4 draws an install-time approval as a prompt (`Approve?
  [y/N]`, line 159) and says "CI fails on unacknowledged deltas" (line 163). Read
  literally beside the open default, a fresh `wzi add` may block a build while `wzi run`
  never asks anything, and no record says which is the rule and which is the example.
- No document says whether a package may run code during a build. The godfile's
  constitution ([research/godfile-2026-09-03.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md),
  non-goals) refuses "arbitrary package install scripts", and nothing in `docs/` did
  before it.
- The 2026-09-02 capability-runtime assessment stated the constraint any answer has to
  keep: "A scoped grant is refused rather than
  widened", and "an attenuation API that silently accepts what it cannot enforce is worse
  than one that does not exist".

The godfile decides the fork. Owner decision D06: "Conventional hosts run unrestricted by
default; audit and restricted modes are first-class; users/deployers bear the default
security burden." D16: "No hidden dependency scripts. Declared build plugins run in a
capability-restricted reproducible sandbox with locked inputs, outputs, and provenance."
Constitution item 10: "Conventional hosts run open by default within OS permissions, with
first-class audit and restricted modes. Capability-native hosts enforce their own stricter
reality." Items G-071, G-074, G-075, and G-076 carry the mechanics. This record is where
those decisions become law without moving what ADR-0123 fixed.

## Program

- [examples/v0.3/root_capability.wzi](../../examples/v0.3/root_capability.wzi) runs today
  with `wzi run` and no flags. Its entry needs `io`; the launch grants exactly `io`; nobody
  is asked. That launch is the open mode this record names, and it is already the corpus's
  shape.
- [examples/v0.3/capabilities.wzi](../../examples/v0.3/capabilities.wzi) is the
  restricted launch: `wzi run report.wzi --allow fs.read:./data --allow
  net:api.example.com`, with `main` attenuating the root to `./data` and one host. Today
  that command line is refused by name, because a scoped grant is an attenuation and
  nothing narrows the root yet
  ([crates/wzi/src/main.rs](../../crates/wzi/src/main.rs), `allowance_error`).
- [launch/readiness.md](../launch/readiness.md) steps 2 through 6 are the demonstration a
  public launch is gated on: inspect a third-party package's computed authority, see a
  change "presented as a review decision", approve or deny it, run with attenuated
  authority, and watch a denied operation fail safely. Steps 3 and 4 are the diff and
  policy this record defines; step 5 is the restricted mode; step 6 is the runtime
  enforcement G-070 delivers.
- The [authority design](../design/authority.md) owns the runtime boundaries and the
  refusal of scoped grants the current runtime cannot enforce.

The three modes, as the CLI will spell them once G-071 lands. The flags that exist today
are the `--allow` and `--deny-all` pair; the mode names and `--audit` are the landing site
this record reserves under [ADR-0122](0122-the-freeze-covers-what-compiles.md):

```text
wzi run app.wzi                                   open: grant the checked need
wzi run app.wzi --audit                           audit: same grant, report every use
wzi run app.wzi --allow io --allow fs.read        restricted: whole effects (built)
wzi run app.wzi --allow fs.read:./data            restricted: scoped (refused until G-070)
wzi run app.wzi --deny-all                        restricted: an empty root (built)
```

## Decision

**A conventional host runs a program open by default, granting the compiler-derived
requirement within the process's OS permissions, with audit and restricted modes as
first-class alternatives; and a package build runs sealed, so nothing a dependency ships
executes before an explicit launch except a declared build plugin inside a
capability-restricted sandbox under explicit recorded trust.** The rest of this section
states the rules.

**Three execution modes on a conventional host.**

1. *Open* (the default): the launch grants exactly the checked entry's ground effect set,
   canonicalized as [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md)
   rules, and nothing beyond what the OS already permits the process. There is no
   interactive prompt. Ordinary `wzi run` never prompts, and CI never prompts; a launch
   either starts or is refused with a diagnostic naming the missing grant.
2. *Audit*: the same grant, with structured reporting of authority use and boundary
   crossings: which effect was exercised, from which package, through which capability,
   and at which boundary (package, native, component). The report is a query result in the
   shape the compiler already emits for `wzi capabilities`, so a tool reads it and a person
   reads the same thing rendered. Audit mode changes what is observed, never what is
   permitted.
3. *Restricted*: the launch mints only the explicit scoped grants it was given and denies
   everything else. `--allow io --allow fs.read` and `--deny-all` are the restricted mode
   as built today, whole effects only. A scoped grant such as `--allow fs.read:./data` is
   an attenuation of the root, exactly as [design/authority.md](../design/authority.md)
   line 118 defines it (`wzi run --allow net:H` wraps `main` with
   `caps.with(net: caps.net.host(H))`). It stays refused rather than widened until G-070
   lands; this record adds no attenuation and changes nothing ADR-0123 says about what the
   root holds.

**A capability-native host maps real handles into the same model.** On a host where a
program receives its authority as handles, such as the Wizard's OS
([os-userland.md](../os-userland.md): "A program receives exactly **one** handle at
birth"), the root capability stands for the handles the loader passed, and the host may
have no open mode at all. The modes above describe what a conventional OS can offer; they
never license a program to hold more than its host handed it.

**Package updates show stable diffs.** An install or update on a conventional host
displays a diff, stable across machines and across runs of the same lockfile, over six
facts: declared ceilings (the `pub` `uses` clauses of
[ADR-0080](0080-uses-projects-nominal-captures.md)), inferred exercise, native code
(the [ADR-0128](0128-there-are-two-foreign-boundaries.md) evidence class of every native
artifact), build plugins, provenance, and artifact identities. Attribution is transitive:
a change deep in the graph is shown against the direct dependency that pulled it in. A
policy file in the project selects one of three dispositions per fact:

- `allow`: apply and record the change with no message;
- `warn`: display the change, record it, and continue; this is the default for runtime
  authority expansion, because the program that would exercise the new authority has not
  been launched yet and the launch is where it is granted or refused;
- `deny`: refuse the change until an explicit acknowledgment is recorded in the lockfile.
  Interactively this is the `Approve? [y/N]` line
  [design/authority.md](../design/authority.md) draws; in CI, which never prompts, it is
  a failed step, which is the "CI fails on unacknowledged deltas" sentence at line 163.
  That sentence describes the `deny` policy, one of three, and a project chooses it.

**The hard line: code that runs during a build needs explicit recorded trust.** The three
dispositions apply to runtime authority. Introducing or expanding code that executes
during a build, whether a build plugin, a native compiler invocation, or a plugin's
declared tool, is refused until a trust entry naming the plugin, its inputs, and its
artifact identity is recorded in the lockfile. `allow` and `warn` do not apply to this
class, because the code runs before any explicit application launch and no launch check
stands between it and the host.

**No package lifecycle shell scripts.** There is no pre-install, post-install, or build
hook that runs a script. A package that needs work done at build time declares a build
plugin. A plugin declares its exact inputs, outputs, environment, tools, network access,
native compiler access, and determinism class. It runs in a capability-restricted sandbox,
writes only through its declared destinations, and is cached under a key over every input
and every toolchain identity, so an undeclared read, write, network, or clock access is
denied and diagnosed rather than silently permitted.

**Unchanged permissions never imply benign behavior.** An update whose diff is empty is
not thereby safe. Integrity (checksums, signatures, attestations), provenance (source and
native-artifact origin), and compromise response (yanks, namespace transfer, registry and
mirror compromise, typosquatting) are separate policy under G-076, and the lockfile records
the evidence class and exact artifacts of every dependency so a policy can require source
builds or approved provenance. The authority diff answers "what can it now do"; it is never
presented as answering "is it what it was".

## Rejected

- Default deny with interactive prompts on `wzi run`. This is the permission ceremony
  beginners learn to click through: [design/authority.md](../design/authority.md) cites
  Android's measured grant rate of about 84% with nothing read, and
  [research/authority.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/authority.md) records Deno's users defaulting to
  `--allow-all` because nothing told them what a program needed. A prompt at launch
  teaches the reflex that makes every later diff worthless, and it makes the first
  impression of the language a dialog box. The checked need already tells the launch what
  to grant; asking a person to confirm what the compiler proved adds a click and no
  information.
- Trusting install scripts under a declared list. A manifest line that says "this package
  runs `build.sh`" declares nothing the compiler can check: a script is arbitrary host
  code, its reads and writes are whatever the shell allows, and a list of scripts is the
  Android permission list again. Only a declared plugin with declared inputs and outputs
  in a sandbox that denies the rest can be diffed, cached, and reproduced.
- One mode, with the OS sandbox as the whole security story. The handoff record says why:
  layer 3 "is not an OS boundary and cannot become one by adding flags". An OS sandbox
  neither knows what the program needs nor attributes an exercise to a package. It
  remains a useful outer wall a deployer may add; it is not a substitute for the grant,
  the report, or the diff.

## Interactions

- Memory: none.
- Effects: the open grant is the entry's inferred ground effect set; the diff's declared
  ceilings are the `pub` `uses` clauses and its inferred exercise is the capture summary,
  both as [ADR-0080](0080-uses-projects-nominal-captures.md) defines them and as `wzi
  effects` already displays them side by side.
- Authority: this record names the modes and the install policy; the root's contents stay
  [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md)'s, attenuation and
  capability-taking primitives are G-070, and the package boundary that gives
  [ADR-0039](0039-ambient-boundary.md)'s `ambient-across-boundary` something to guard is
  G-073. An `ambient` declared by a dependency remains the diff's honest red flag.
- Concurrency: none beyond what
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) says about moving an
  exclusive capability between tasks; a mode does not change it.
- Tooling: `wzi run`, `wzi test`, `wzi repl`, package examples, policy files, and help
  text state the same three modes in the same words (G-071 acceptance). `wzi test` and
  `wzi repl` already take the two restricted-mode flags
  ([design/authority.md](../design/authority.md) line 108). The audit report and the
  install diff are query results the LSP and MCP frontends serve unchanged.
- Native and component boundaries: a native artifact appears in the diff under its
  [ADR-0128](0128-there-are-two-foreign-boundaries.md) evidence class, and an
  `opaque-native` artifact is shown as full-authority-equivalent, never as a peer of
  `fs.read`. A component's imports are enforced by the component runtime in every mode. A
  plugin's native compiler access is a declared field, not an inherited one.
- Self-hosting: the self-hosted compiler ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md))
  is built under this rule like any package; the seed toolchain's identity is part of the
  cache key, and the fixed-point build declares its inputs the way a plugin does.

## Migration status

Pre-baseline, milestone M2 (v0.3 part 2). No project is pinned before the Foundation
Baseline ([ADR-0126](0126-stability-is-earned-in-stages.md)), so nothing migrates and no
epoch is needed ([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). The
open mode is what `wzi run` with no flags already does, so a program that runs today runs
identically after the modes are named. At the Foundation Baseline the mode names, the
policy vocabulary (`allow`, `warn`, `deny`), and the build-plugin declaration are part of
the declared language level and change only under its migration law.

## Acceptance

research gate: the capability-runtime threat model before implementation freeze (G-072,
the M2 entry gate), which maps confused deputies, over-delegation, capture in closures,
path and symlink attacks, DNS rebinding, task transfer, component imports, native escape,
and cleanup after cancellation to prevention, detection, explicit trust, or unsupported
status; then the policy tests G-074 names: `allow`, `warn`, and `deny` each exercised,
non-interactive CI, and transitive attribution. What is built today is pinned by
[`crates/wizc/tests/capabilities.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/capabilities.rs)
(`a_launch_grants_least_authority`, `both_backends_transport_the_same_root`) and the
scoped-grant refusal in [crates/wzi/tests/cli.rs](../../crates/wzi/tests/cli.rs).

## Rationale

The two halves of D06 and D16 look opposed and are one rule read at two times. At launch
the compiler has already proved what the program needs, so a grant equal to that need is
the least authority any prompt arrives at, and a prompt only makes it worse by
training the reflex to accept. Before launch nothing has been proved about a build plugin
except what it declares, so declaration is the only thing there is to trust, and trust in
it has to be recorded because no later check can revoke what already ran. Open at run,
sealed at build, is the same principle: authority is granted where the evidence for it
exists.

The prior art is the failure catalog in [research/authority.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/authority.md).
WASI's machine-derived import list is the model for the build-plugin declaration; Capsicum
says entry-point provisioning has to be the native idiom, which is why the open mode is the
one with no flags; Deno's `--allow-all` habit is what a prompt produces when the tool
cannot say what is needed, and Wizzy's effect system is exactly the missing tool; Android's
grant rate is why approval is a diff and never a list; and the Java SecurityManager's
hand-written policy separate from code is what a lifecycle script list would recreate.

Making `warn` the default for runtime authority expansion rather than `deny` follows from
the open mode. The update is not the launch. A program that gains a dependency with a new
`fs.write` is refused at launch in restricted mode and is granted it in open mode, and in
both the decision is made where the authority is exercised, with the diff having already
told the reader what changed. A project that wants the update itself to stop says so in a
policy file, and CI reads the same file; that is what keeps CI from ever needing a prompt.

Keeping integrity and provenance out of the authority diff is what makes the diff honest.
A compromised release that changes no effect is invisible to the diff by construction, and
a diff presented as a safety verdict would be the theater ADR-0009 built manifests to
avoid. G-076's separate policy is where that threat is answered, and the launch-gate
checkbox in the godfile's Foundation Baseline list requires the public security model to
say so in as many words.

## Revisit if

A deployment class appears where open-by-default is unsafe for ordinary users and audit
mode cannot make the danger visible before it is exercised. The candidate is a host that
is neither a conventional OS nor capability-native, where the process's OS permissions
are so wide that the checked need is itself the hazard and no report arrives in time to
matter. The answer there is a host profile that has no open mode, the way the Wizard's OS
has none, recorded as its own decision; it is not a prompt on `wzi run`.

**Amended 2026-11-09.** [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) reads "restricted" as any launch that names `--allow` or `--deny-all`, whole-effect or scoped, so the third mode "mints only the grants the flags name", and defines `--audit <path>` and its report. [ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md) adds `warning[unconfined-child]` before `main` when a restricted launch grants `process`.

**Amended 2026-11-15.** A restricted launch refuses a program that reaches an `opaque-native` binding unless `--allow native:<module>.<binding>` names it, and a launch that grants one prints `warning[unconfined-native]` before `main` ([ADR-0208](0208-two-corrections-close-the-claims-audit.md)).

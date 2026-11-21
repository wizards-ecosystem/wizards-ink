# ADR-0187: Host modes are launch flags, and an audit is a run report

- Status: accepted
- Date: 2026-11-09
- Amended by: [ADR-0208](0208-two-corrections-close-the-claims-audit.md) (the `native:<module>.<binding>` grant), [ADR-0212](0212-a-restricted-launch-names-every-native-binding-it-runs.md) (the grant covers both native classes and must name a reached binding)
- Amends: [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) (what restricted
  mode mints, the flag grammar, and the audit report), and
  [ADR-0033](0033-information-flow.md) (`--deny <effect>` never existed)
- Extends: [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md) (the root carries a bound
  per entry), [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (bounds are enforced
  at attenuation)

## Problem

[ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) defines three host modes and
reserves their spellings, and two things in the tree contradict what a user can type.

- ADR-0129's third mode says restricted launch "mints only the explicit scoped grants it was given", and
  [ROADMAP.md](../../ROADMAP.md) lines 251-253 repeat it: "restricted mode mints only scoped grants". But
  the same record's own command list has `wzi run app.wzi --allow io --allow fs.read` as restricted mode
  "(built)", and those are whole effects. Read literally, the built mode is not the mode.
- `--deny <effect>` appears twice as if it were a flag: ADR-0033 line 51 ("deniable with `--deny
  declassify`") and [ADR-0039](0039-ambient-boundary.md) line 53 ("`--deny ambient` still shrinks an
  allowance"). The launch has only `--allow` and `--deny-all`
  (`crates/wizc/src/authority.rs` lines 56-70), and
  [design/authority.md](../design/authority.md) line 108 documents only those. A second flag would give
  the command line two ways to select the same canonical grant, which ADR-0123 says it must not.
- A scoped grant such as `--allow fs.read:./data` is refused by name
  (`AllowanceError::Scoped`, `crates/wizc/src/authority.rs` lines 58-66) because attenuation did not
  exist. ADR-0184 adds it, and there is still no grammar for what follows the colon, per effect.
- Audit mode is "structured reporting of authority use", with no shape. Serve, MCP and the CLI would
  each invent one.

## Program

[`examples/site/authority.wzi`](../../examples/site/authority.wzi) is the accepted program for the
launch flags today. The launches this record admits, on a program that reads one directory and calls one
host:

```text
wzi run report.wzi                                       open
wzi run report.wzi --audit audit.json                    open, with a run report
wzi run report.wzi --allow io --allow fs.read            restricted: whole effects
wzi run report.wzi --allow fs.read:./data --allow net:api.example.com   restricted: scoped
wzi run report.wzi --deny-all                            restricted: an empty root
wzi test --allow fs.read:./fixtures --audit audit.json   a test run under the same flags
```

## Decision

**A mode is a property of the launch flags and not a setting.** The launch is *open* when it has no
`--allow` and no `--deny-all`; it is *restricted* when it has any `--allow` or `--deny-all`, whole-effect
or scoped; and `--audit <path>` composes with either. ADR-0129's "mints only scoped grants" is read as
"mints only the grants the flags name". `--deny <effect>` never existed and is not added: `--allow` and
`--deny-all` already select between refusal and one canonical grant. A scoped grant is
`Allowance::parse`'s new grammar, one form per effect: `fs.read:<path>`, `fs.write:<path>` and
`fs:<path>`; `env:<NAME>[,<NAME>...]`; `net:<host>[:<port>]`, `net.connect:<host>[:<port>]` and
`net.listen:<host>:<port>`; and `process:<executable>`. The effects `io`, `time`, `random`, `proc` and
`secrets` take no target, and a target on them is the error "`time` takes no target". Several scoped
grants for one effect union. The root carries one `(effect, bound)` per entry, `Launch::authorize` still
refuses an effect the grant does not cover, and a bound is enforced when a capability is narrowed
([ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md)). `wzi test` and `wzi repl` take
the same flags. **An audit is a decorator over the driver that records admissions**, and `--audit` changes
what is observed, never what is permitted. The report is the serde type `AuditReport { mode, root:
[{effect, target?}], events: [{index, kind, effect, capability, from, target, operation, module,
boundary, enforcer}], summary, static: Manifest }`, defined in `wizc::authority` so every surface shares
it. `kind` is one of `minted`, `attenuated`, `delegated`, `received`, `revoked`, `exercised` and
`denied`; `boundary` is one of `package`, `task`, `external-child`, `native` and `component`; `enforcer`
is [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md)'s `Enforcer`, and `static` is
what `wzi capabilities --json` prints for the same program. `wzi run --audit <path>` writes the report at
exit, `wzi test --audit` aggregates it per test block, and `wzi repl --audit` writes it at session end.
No launch path reads standard input. Policy files, which a project would check in, wait for the package
model (G-073) and G-074, and nothing here names them.

## Rejected

- **Add `--deny <effect>`.** It would read naturally and give the command line a second path to the
  same grant. A flag is a filter that selects refusal or one canonical grant (ADR-0123), and a deny would
  need a rule for when it wins over an allow.
- **A prompt in restricted mode.** [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)
  refuses it: a launch starts or is refused, and CI never waits on a person.
- **Read "restricted" as scoped grants only.** It would leave `--allow io --allow fs.read` and
  `--deny-all` outside any mode while they are built and used.
- **A single audit stream of printed lines.** A line a person reads cannot be diffed or aggregated per
  test block; the structured report is what a tool reads and a person reads rendered.
- **A serve or MCP audit query in M2.** G-071's acceptance names the CLI, the REPL, tests, examples,
  policy and help, and no query. The shared type leaves the door open without building the surface.

## Interactions

- **Memory:** none.
- **Effects:** none. The grammar adds bounds to existing effects and no effect.
- **Authority:** this is layer 3 of [design/authority.md](../design/authority.md). A flag stays a filter
  that selects between refusal and one canonical grant, and a scoped grant is enforced at attenuation.
  The audit's `denied` events carry the `Denial` of ADR-0184.
- **Concurrency:** none. Events carry the scheduler's order, which the trace already fixes.
- **Tooling:** `wzi run`, `wzi test` and `wzi repl` gain `--audit`; `wzi --help` lists the flags in the
  order the CLI reference page does; the site's CLI reference and `examples/site/authority.wzi` change.
- **Native and component boundaries:** `boundary` names where an admission happened, and
  `native` and `component` events use the same shape when those boundaries land.
- **Self-hosting:** none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). The scoped forms were refused and
are now accepted; no command that launched changes meaning. `--deny` was never accepted. There is no
epoch ([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

## Acceptance

Task A3 of the M2 plan. `crates/wzi/tests/cli.rs` covers `--audit <path>` on `run`, `test` and `repl`
with each event kind and its `enforcer`, `--audit` changing no outcome, `wzi --help` matching the
CLI reference's order, and no launch path reading standard input.
[`crates/wizc/tests/authority.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/authority.rs) covers the scoped grammar for every effect, including "`time` takes no
target", a union of two scoped grants, and `static` equal to `wzi capabilities --json`. The research gate
is the NDSS 2025 finding below, which motivates a persisted audit and is not an executable.

## Rationale

The NDSS 2025 study of Deno's permission system ("Welcome to Jurassic Park") finds coarse permissions
and the operating system's ambient authority are what its model lacks and recommends persisted
fine-grained manifests. Per-effect scoped grants answer the first, and a report that carries the
static manifest beside the observed events is the persisted shape that lets a reviewer compare a run to
what the checker said it could do. Keeping the report in `wizc::authority` follows the precedent of
`wzi capabilities`: one type, many surfaces. Dropping `--deny` follows ADR-0123's rule that the command
line shapes nothing but refusal.

## Revisit if

A user needs to subtract one scoped target from a wider allow, which no union of positive grants can
say, and would justify a deny form with its own precedence rule. Or the first policy file (G-074) needs
a shape the flag grammar cannot spell, which would move the grammar's owner to the policy format.

**Amended 2026-11-15.** The scoped grammar gains `native:<module>.<binding>`, which grants one `opaque-native` binding and is no effect, so no effect grant covers it ([ADR-0208](0208-two-corrections-close-the-claims-audit.md)).

**Amended 2026-11-16.** `native:<module>.<binding>` grants one native binding of either class, and a `native:` grant that names no binding the program reaches is refused; an effect grant the program does not use is still accepted ([ADR-0212](0212-a-restricted-launch-names-every-native-binding-it-runs.md)).

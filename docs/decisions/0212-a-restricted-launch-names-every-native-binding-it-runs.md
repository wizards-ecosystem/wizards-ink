# ADR-0212: A restricted launch names every native binding it runs

- Status: accepted
- Date: 2026-11-16
- Amended by: [ADR-0223](0223-eight-corrections-close-the-security-audit.md) (a restricted launch loads only the libraries of the bindings it names)
- Amends: [ADR-0208](0208-two-corrections-close-the-claims-audit.md) decision 2 (which native
  reaches need a flag, what an unmatched flag does, and what the warning names), and
  [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) in what the
  `native:<module>.<binding>` grant covers

## Problem

ADR-0208 made a restricted launch refuse an `opaque-native` reach unless a flag names its binding,
and exempted `trusted-native`: "A `trusted-native` binding runs under its contract's `uses` row,
which the launch already compares, and needs no flag." The M3 audit ran the case that sentence
allows.

- The program being launched writes the `trust` clause, so a program granted nothing runs native
  code by declaring its own binding `trust trusted-native`. Under `wzi run --deny-all`, such a
  binding with no `uses` row wrote a database file and exited 0; the same file with
  `trust opaque-native` was refused. ADR-0208 rejected letting the `[audit]` table grant a reach
  because "under `--deny-all` it would be the untrusted program granting itself"; the `trust`
  word is the same self-grant.
- The `uses` row the launch compares is written by the same party and is optional
  ([spec 15](../spec/15-foreign-boundaries.md#evidence)). Even when it is written, ADR-0197's table
  gives `trusted-native` no memory isolation and no crash containment, so a binding that declares
  `uses io` is unconfined native code under `--allow io`.
- `--allow native:nope.nothing` on a program that reaches no such binding printed
  `warning[unconfined-native]: this launch grants the opaque-native binding nope.nothing` and ran.
  A grant that names nothing was announced as a grant.

## Program

[`native_trusted_by_its_own_header-03.wzi`](../../crates/wizc/tests/fixtures/embedded/programs/capability_threats/native_trusted_by_its_own_header-03.wzi)
is ADR-0208's program with its binding's header changed to `trust trusted-native`:

```text
$ wzi run --deny-all
error: this program uses the trusted-native binding `main.toucher`, whose contract the launch trusts and cannot confine, and you did not allow it
  = help: add --allow native:main.toucher, or drop the flags to grant everything it declares
$ wzi run --allow native:main.toucher
warning[unconfined-native]: this launch grants the trusted-native binding `main.toucher`, which runs with this host's authority; none of the other grants confine it
$ wzi run --allow native:main.toucher --allow native:main.nothing
error: `--allow native:main.nothing` names no binding this program uses
  = help: drop the flag, or name a binding as `wzi capabilities` lists it
```

The package-interop application reaches the `trusted-native` `zstd` binding of `zstd_sys` beside
the `opaque-native` `sqlite` binding, so its restricted launches name both.

## Decision

**Under a restricted launch every native binding the entry reaches, `trusted-native` or
`opaque-native`, runs only when `--allow native:<module>.<binding>` names it; the declared class
changes how the reach is reported and never whether it needs the flag.** When the entry (for
`wzi test`, the selected test blocks; for the REPL, an entry) reaches a binding no flag names, the
launch refuses before anything runs, naming the binding, its class and the flag. A launch that
grants a binding it reaches prints `warning[unconfined-native]` before `main`, naming the class,
for both classes: the warning says no other grant confines the binding, and ADR-0197's table holds
that for `trusted-native` as for `opaque-native` (no memory isolation, no crash containment, and a
contract the launch trusts). **A `native:` grant that names no binding the entry reaches is refused
with `` `--allow native:<binding>` names no binding this program uses``**, and is never announced.
The REPL session starts empty and holds no lock, so no binding can load in it; a `native:` grant
on `wzi repl` names nothing the session reaches and is refused the same way. The other `--allow`
forms keep [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md)'s rule that broader
or redundant flags produce an identical root, so an effect grant the program does not use stays
accepted: it grants nothing and announces nothing. Open launches are unchanged.

## Rejected

- **Keep the exemption and treat a root-package `trusted-native` binding as opaque.** A
  dependency's class is reviewed at install, but the install reviewer is the project's own author,
  the party a restricted launcher distrusts; and a `trusted-native` binding with a `uses` row is
  still unconfined native code.
- **Require a flag only for a `trusted-native` binding with an empty `uses` row.** The row is
  written by the binding's author and the launch cannot check it against what the library does.
- **Ignore an unmatched `native:` grant silently, as an unused effect grant is ignored.** An effect
  grant only shrinks what the checked entry needs; a `native:` grant names one binding to run with
  host authority, and accepting a name that matches nothing leaves a typo in the binding's module
  path looking like a grant until the real binding is refused.
- **Refuse every unused `--allow` flag.** ADR-0123 makes broader flags a supported spelling of the
  same root; a launcher that grants `fs` to a program reading one directory is not wrong.

## Interactions

- **Memory, concurrency, self-hosting:** none.
- **Effects:** none. `native` is still no effect, and no `uses` row changes.
- **Authority:** layer 3 of [design/authority.md](../design/authority.md). The class stays a
  report beside authority, as ADR-0197 says; what changes is that no class is a grant. A build
  plugin's grants have no `native` form, so a plugin that reaches native code of either class is
  refused.
- **Tooling:** `wzi run`, `wzi test` and the REPL render the refusal, the unmatched grant and the
  warning with the class; `wzi capabilities` is unchanged.
- **Native and component boundaries:** a component reach is `component-enforced` and needs no
  flag; its boundary is the callables handed at instantiation.
- **Packages:** none. A lock's `native` entries and `max_evidence` are unchanged.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). A restricted launch
that ran a `trusted-native` binding is now refused and says which flag to add; a launch with a
`native:` grant that names nothing, and a `wzi repl` given one, are now refused. The tree's one
such launch, the package-interop application's, gains `--allow native:zstd_sys.zstd_binding.zstd`.

## Acceptance

`callbacks_cannot_launder_authority_past_the_launch_filter` in
`crates/wizc/tests/capability_threats.rs` refuses the self-declared `trusted-native` binding under
`--deny-all`, admits it under its grant with the class recorded, and refuses an unmatched grant.
`crates/wzi/tests/package_interop.rs` runs the application with both native grants and reads both
warnings.

## Rationale

ADR-0208's own reasoning settles it: a boundary is only as narrow as its widest path, and a word the
launched program writes cannot be what the launcher relies on. The flag already exists and already
names one binding, so the change removes an exemption instead of adding a mechanism. Refusing a
grant that names nothing keeps the one line a reviewer reads before `main` true.

## Revisit if

A hardware-isolated or verified native call appears that a restricted launch could confine, which
would let some native reach be granted by effect (ADR-0208's condition); or a policy file (G-074)
takes over native grants for a project, which would decide where an unmatched name is reported.

**Amended 2026-11-21.** A restricted launch loads the library of no binding but those its `native:` grants name and the entry reaches, and an open launch only those the entry reaches; no launch loads the library of a binding nothing reaches ([ADR-0223](0223-eight-corrections-close-the-security-audit.md)).

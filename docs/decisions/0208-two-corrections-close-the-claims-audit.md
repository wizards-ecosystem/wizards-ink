# ADR-0208: Two corrections close the claims audit

- Status: accepted
- Date: 2026-11-15
- Amended by: [ADR-0212](0212-a-restricted-launch-names-every-native-binding-it-runs.md) (decision 2:
  a `trusted-native` reach needs the flag too, and an unmatched grant is refused)
- Amends: [ADR-0128](0128-there-are-two-foreign-boundaries.md) and
  [ADR-0197](0197-evidence-is-a-set-a-wrapper-cannot-shrink.md) in how the empty evidence set is
  spelled, [ADR-0192](0192-package-integrity-is-identity-signature-and-drill.md) in the values
  `max_evidence` takes, and [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)
  and [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) in what a
  restricted launch grants

## Problem

The major-claims audit G-111 requires before the Foundation and Bootstrap Baseline found two places
where the records themselves word something the evidence does not support.

**A foreign-boundary class says `proved`.** ADR-0128 and ADR-0197 name the class of a callable that
reaches no foreign code `proved`, and `wzi capabilities` prints `Evidence: proved` for every such
function, `hello.main` included. [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
closes the evidence vocabulary at the classes [design/formal.md](../design/formal.md) lists, where a
proof is `argued` or `mechanized`, and T1 to T7, the theorems that would back such a word, are only
`specified`. The [claims matrix](../launch/claims.md) forbids "proven memory-safe" and its review
greps public copy for `proof`. The label is the language calling its own code proved.

**A restricted launch runs opaque native code.** ADR-0129's restricted mode "mints only the grants the
flags name and denies everything else" (as ADR-0187 reads it), and an `opaque-native` reach is
full-authority-equivalent whatever its contract says ([spec 15](../spec/15-foreign-boundaries.md#evidence)).
But the launch check reads effects only, and a binding function's `uses` is optional, so a binding
with no `uses` adds nothing to the row the launch compares. Run with `wzi run --deny-all`, a program
whose `main` calls such a binding wrote a file through it and exited 0. `wzi capabilities` reported
"nothing: no compiler-reported authority" for it, and the one signal, `warning[opaque-native]`, needs
`--audit`. No flag could name the reach, so restricted mode had no way to grant it or refuse it.

## Program

A binding with no `uses` and `trust opaque-native`, called from a `main` with no clause:

```wzi
enum TouchError {
    Other(Int)
}

fn from_code(code: Int64) -> TouchError {
    Other(code)
}

binding toucher from "libtouch" {
    abi c
    trust opaque-native
    affinity any
    twin none
    error TouchError

    fn touch() -> Int
        symbol "wzk_touch"
        returns value
        callbacks none
        reentrancy none
}

fn main() {
    let n = toucher.touch()
    assert n == 7
}
```

```text
$ wzi run --deny-all
error: this program uses the opaque-native binding `main.toucher`, which runs with full host authority, and you did not allow it
  = help: add --allow native:main.toucher, or drop the flags to grant everything it declares
$ wzi run --allow native:main.toucher
warning[unconfined-native]: this launch grants the opaque-native binding `main.toucher`, which runs with this host's authority; none of the other grants confine it
```

## Decision

1. **The empty evidence set is spelled `checked`.** The four foreign-boundary classes are `checked`,
   `component-enforced`, `trusted-native` and `opaque-native`, and `checked` replaces `proved` on every
   surface: the `Evidence` line of `wzi capabilities`, `--explain-evidence`, the query API's
   `EvidenceClass`, `wzi doc` and the `max_evidence` policy value. Its meaning is unchanged: the
   compiler checked every line the callable reaches and nothing foreign is under it. These four name
   what is checked about a reach; they are a second axis beside the evidence classes of
   design/formal.md and claim no proof. A package file that writes `max_evidence = "proved"` is
   refused with a message naming the new word. A lock row's `native` entries name only foreign classes,
   so no lock carried the old word.
2. **A restricted launch runs an opaque-native reach only when a flag names its binding.** When the
   entry (or, for `wzi test`, a selected test block; for the REPL, an entry) reaches an
   `opaque-native` binding, a restricted launch refuses before anything runs unless
   `--allow native:<module>.<binding>` names it, and the refusal names the binding and the flag. The
   name is the declaring module's path and the binding's, so a dependency cannot borrow a grant meant
   for another package's binding of the same name. `native` is the grant form of a reach, not an
   effect: it takes exactly one binding, `--allow native` without one is an error, and no effect
   grant covers it. Several flags union. A launch that grants a binding prints
   `warning[unconfined-native]` before `main`, as a launch that grants `process` prints
   `warning[unconfined-child]` ([ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md)).
   An open launch is unchanged. A `trusted-native` binding runs under its contract's `uses` row, which
   the launch already compares, and needs no flag. A build plugin's grants have no `native` form, so a
   plugin that reaches opaque native code is refused. `wzi capabilities` lists an opaque-native reach
   among the inferred requirements as `opaque-native (full-authority equivalent)` with the bindings
   reached.

## Rejected

- **Renaming the whole axis.** "Evidence class" is the name the query API, the lock, the policy key
  and four records use, and only the one word claimed more than the evidence holds.
- **Letting the `[audit]` acknowledgment grant the reach.** It is written by the project being
  launched, so under `--deny-all` it would be the untrusted program granting itself; ADR-0197 keeps
  it a way to silence a report, not to permit anything.
- **Granting opaque native code with `--allow process`.** Both are full-authority-equivalent, but a
  grant that names one hazard and admits another is a grant the reader cannot read.
- **Refusing every opaque-native reach in restricted mode.** It would leave no restricted launch able
  to run a program that needs one known library, which pushes that user to an open launch that grants
  everything else as well.
- **Warning in open mode without `--audit`.** No record asks for it; open mode grants what the
  program declares, and audit mode is where the report lives.

## Interactions

- **Memory, effects, concurrency:** none. `native` is no effect, so no `uses` row changes.
- **Authority:** this is layer 3 of [design/authority.md](../design/authority.md). A flag still only
  selects refusal or a grant. The audit report's `root` lists effect grants as before; the native
  grant shows in the `exercised` events its calls already record.
- **Packages:** `max_evidence` takes `checked`; nothing in a lock changes.
- **Native and component boundaries:** the class table is unchanged except its first row's name.
- **Tooling:** `wzi run`, `wzi test` and `wzi repl` take the grant and print the warning; the
  capabilities report gains the opaque-native row.
- **Self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project is
affected. A restricted launch that ran an opaque-native binding is now refused and says which flag to
add; `proved` is refused in `max_evidence` with its replacement named.

## Acceptance

`crates/wzi/tests/package_interop.rs` runs the package-interop application, which reaches the
`opaque-native` `sqlite` binding, under a restricted launch without the grant, which is refused naming
the binding with exit 1 and no output from `main`, and with `--allow native:`, which runs and warns
`unconfined-native`; its audit runs carry the grant. The `Evidence: checked` line and the policy value
are read through the existing capabilities and package surfaces.

## Rationale

A claim is only as strong as the word that states it, and a boundary is only as narrow as its widest
path. The first correction takes a proof word off code that has no proof. The second makes restricted
mode mean what ADR-0129 says, using the grammar ADR-0187 already gave a scoped grant, and puts the
grant in the command line a reviewer reads, beside the warning ADR-0186 established for the other
full-authority reach.

## Revisit if

A hardware-isolated or verified native call appears that a restricted launch could confine, which
would let some native reach be granted by effect; or a policy file (G-074) needs to grant native code
for a whole project, which would move the grant's owner to that file.

**Amended 2026-11-16.** A restricted launch runs a native binding of either class only when `--allow native:<module>.<binding>` names it, the warning names the class, and a `native:` grant that names no binding the entry reaches is refused, the REPL's included; the sentence exempting `trusted-native` no longer holds ([ADR-0212](0212-a-restricted-launch-names-every-native-binding-it-runs.md)).

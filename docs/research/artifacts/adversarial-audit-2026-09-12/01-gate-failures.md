# 01. Gate failures

Severity: blocking. Nothing else in this audit matters until the required gates
pass, because `AGENTS.md` makes them the precondition for any commit.

**This packet is timestamped.** The working tree moved while the audit ran:
`crates/wizc/src/check/determinism/` was edited by the task agent at 12:16, 12:18
and 12:24 on 2026-09-12, between the audit's first and last gate runs. Everything
below is as of **2026-09-12 12:28 MDT**. Re-run before acting; the specific
failure will likely have moved again. The durable finding is F1.3, which is why
it is in this packet at all.

## State of the gates at 12:28

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo fmt --manifest-path fuzz/Cargo.toml --all -- --check` | pass |
| `cargo clippy --all-targets` | **pass, no warnings** |
| `cargo test -p wizc --lib` | **1 failure** |

## F1.1 One metering test fails

```
check::determinism::tests::full_pass_has_fixed_exact_and_one_under_resource_boundaries
  crates/wizc/src/check/determinism/tests.rs:1095

  left  (actual):   work: 15949, storage: 144180, diagnostics: 1
  right (expected): work: 16053, storage: 145204, diagnostics: 1
```

Reproducible: `cargo test -p wizc --lib check::determinism::tests::full_pass_has_fixed`.

The deltas are `work -104` and `storage -1024`. The storage figure is worth a
look before anything is changed: `LOGICAL_NODE_BYTES` is 64 and
`LOGICAL_SLOT_BYTES` is 8 (`crates/wizc/src/compiler_control.rs:18`), so 1,024 is
exactly 16 nodes or 128 slots. That is a structural quantity, not noise, and it
should be possible to name which owner stopped being charged.

The implementation is currently charging **less** than the test expects, which is
the direction that matters: a storage owner that is no longer admitted is a real
accounting hole, not a test that drifted. Establish which of the two is correct
before touching either.

## F1.2 Two earlier failures were fixed during the audit

Recorded so the handoff is not read as stale. At 11:50 this same suite failed
with two different tests:

```
local_updates_merge_once_and_keep_the_last_value_and_existing_callable
  tests.rs:522   env_count()  left: 3, right: 2
every_local_update_poll_is_atomic_on_failure_cancellation_and_panic
  tests.rs:561   polls.get()  left: 10, right: 8
```

Both now pass. Two clippy warnings reported at the same time
(`storage.rs:1203` dead `value_with_unknown_path`, and `shapes.rs:666`
`push_projected` at 8 arguments against a threshold of 7) are also gone; clippy
is clean. No action needed on any of the four. They are listed because they are
the evidence for F1.3.

## F1.3 The durable finding: exact-total metering tests are brittle

This is the part worth keeping after the current failure is fixed.

Three distinct failures appeared in one 40-minute window, in one subsystem, all
of the same shape: a test pins an exact absolute count (`env_count() == 2`,
`polls == 8`, `work == 16053`, `storage == 145204`) and an implementation change
moved it.

The exactness is deliberate and it is the right instinct. `STATUS.md` claims
"exact typed refusal one unit of work short of the need", and a test that
asserted only "roughly this much work" could not defend that claim. So the answer
is not to loosen the assertions.

The problem is that an absolute grand total gives no information about **which**
owner changed. `work: 15949` against `16053` tells a maintainer that something in
a full checker pass moved by 104 units and nothing about where. The cheapest
response under time pressure is to paste the new number in, and that response
silently converts a correctness gate into a change detector. If F1.1 is in fact a
dropped storage admission, updating the constant would hide exactly the bug the
test exists to catch.

Two things would keep the strength and remove the trap:

1. **Assert a composition, not just a sum.** Where the test already knows the
   fixture, assert the per-phase or per-owner subtotals that add to the total.
   A failure then names the phase whose accounting moved.
2. **Require a justification for every constant change.** When one of these
   numbers moves, the commit that moves it should say which owner's admission
   changed and why the new figure is right. A moved metering constant with no
   stated cause is indistinguishable from a regression.

This matters more than any single red test because the subsystem is under active
development, these constants will keep moving, and the failure mode is silent.

Acceptance: `cargo test --workspace` clean; the F1.1 delta explained by a named
owner rather than by an updated constant; a decision recorded on whether the
exact-total tests grow per-owner subtotals.

## Note on measuring gates

The first attempt at this audit read the suite as passing because
`cargo test --workspace 2>&1 | tail -60` returns `tail`'s exit code, not
`cargo`'s. Assert on the `test result:` line, or run the command unpiped. A piped
gate that always exits 0 is worse than no gate. The same trap applies to any CI
step that pipes a gate into a formatter.

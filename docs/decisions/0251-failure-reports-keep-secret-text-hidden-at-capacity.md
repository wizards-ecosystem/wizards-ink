# ADR-0251: Failure reports keep secret text hidden at capacity

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) (ordinary text in failures)

## Problem

A service that wrapped many distinct strings could lose the protection of its first
string even while it held that secret. The VM also showed the text of a wrapped string
returned in an entry error that native code redacted.

## Program

[The fault-report program](../../crates/wizc/tests/fixtures/embedded/programs/secrets/a_fault_report_leaves_secret_text_out-01.wzi)
exposes a token as text and asks for the failure that mentions it. A service can
continue to handle other inputs while that text is live.

## Decision

Each run remembers up to 1,024 distinct texts of at least 12 UTF-8 bytes from
`secrets.wrap` and successful `secrets.expose`, up to 1 MiB of text in total. A duplicate
costs nothing. A text that would exceed either bound switches the run permanently
to masking whole diagnostic strings of at least 12 bytes and releases the stored texts.
Panic messages, fault text and the displayed error returned from `main` use this rule.
The sealed value still displays as `<redacted>` regardless of length or history.

## Rejected

- Evicting any entry can reveal a value the service still uses.
- Keeping an unlimited history makes memory proportional to traffic.
- Tracking only living secrets misses a plain copy that outlives the sealed value.

## Interactions

The runtime clears the retained byte buffers on release. Tasks share one run's state.
Ordinary output, authority grants and effects do not change. The VM, native runtime
and Core agree on entry errors. The compiler, tools and components gain no new API.

## Migration status

Before the Foundation Baseline, a pinned program that adopts this compiler can see
less diagnostic text after many distinct secrets. Execution and exit codes are unchanged.

## Acceptance

[The secrets check](../../crates/wizc/tests/secrets.rs) exercises the normal and full
states on both engines. [The entry error](../../crates/wizc/tests/programs/core/an_entry_error_is_the_programs_outcome.wzi)
returns an error containing an ordinary copy of wrapped text.

## Rationale

The text is already public to the program. The extra protection belongs at the point
where a failure would expose it to someone else. If the run can no longer distinguish
which long text is protected, withholding that text keeps the memory bound and the
failure status.

## Revisit if

A bounded representation can preserve more useful diagnostics without ever forgetting
protected text, or a program needs control over which parts of a report may be shared.

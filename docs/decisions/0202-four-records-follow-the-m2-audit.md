# ADR-0202: Four records follow the M2 audit

- Status: accepted
- Amended by: [ADR-0253](0253-macos-process-identities-use-their-start-time-and-boot.md) for macOS child identity
- Date: 2026-11-14
- Amends: [ADR-0185](0185-a-host-wait-is-a-completion-the-driver-reports.md) in when the scheduler
  polls the driver, [ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md)
  in what `terminate` answers for an identity the host cannot check,
  [ADR-0192](0192-package-integrity-is-identity-signature-and-drill.md) in which names the near-name
  rule compares, and [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)
  in what bounds a component store

## Problem

The audit of M2 on 2026-11-14 changed four behaviours that an accepted record words differently.
Each change is small and each is right, but a record that says otherwise is law, so the records have
to say what the code does.

## Program

A guest that grows its memory without limit inside a supervised request; a pure computation that
performs no host operation; `process.terminate` on macOS, where the host cannot tell when a process
started; and two three-letter package names one edit apart, such as `fmt` and `fmtx`.

## Decision

1. **The scheduler polls the driver only while a host operation is outstanding.** ADR-0185 says it
   drains `complete(false)` once per turn when the ready queue is not empty. With nothing submitted
   there is nothing to complete, so that poll is skipped. Signals are still delivered through the
   driver's `signal` request each turn.
2. **`terminate` on an identity the host cannot verify is an error.** ADR-0186 says terminate never
   acts on a mismatched identity. Where the host cannot read a start time at all, the identity is
   unverifiable, and `terminate` answers an unsupported-operation error instead of reporting success
   for an action it did not take. A process that is gone still answers success.
3. **The near-name rule compares names of at least four letters.** ADR-0192 says publish refuses a
   name at edit distance one from a held one. Between shorter names one edit is not evidence of
   confusion, so the rule, and the install warning that shares it, start at four letters.
4. **A component store has fixed limits.** ADR-0196 sets no fuel or epoch budget and says a call is
   bounded only by the component. A store now holds at most four linear memories of 1 GiB each,
   sixteen tables of 2^20 elements and sixty-four instances, and growth past a limit traps and is
   contained as any trap is. Time stays unbounded as ADR-0196 decided.

## Rejected

- **Reverting the four changes.** Each record's wording predates the case that showed the gap; the
  Program names the case for each.
- **Editing the four records in place.** A record keeps its meaning; an amendment says what moved.

## Interactions

- **Memory, effects, authority:** none beyond the four points.
- **Concurrency:** point 1 changes no observable order: a driver reports only completions it holds.
- **Native and component boundaries:** point 4. A guest that needs more than 1 GiB is refused by its
  own trap, which a supervisor can report.
- **Tooling, self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project is
affected.

## Acceptance

[Chapter 14](../spec/14-packages.md) states the four-letter floor,
[chapter 15](../spec/15-foreign-boundaries.md) states the store limits, and
[chapter 13](../spec/13-effects.md) states what `terminate` answers.

## Rationale

These are the places where reading the code against the law found the law one case short. Recording
them keeps the rule that code never contradicts a record without pretending the first wording
covered a case it did not.

## Revisit if

A component needs more than the store limits, or a host gains a way to verify a process identity
that this record treats as unverifiable.

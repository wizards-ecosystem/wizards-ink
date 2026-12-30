# ADR-0265: Rehearsals qualify clients without requiring a vendor

- Status: accepted
- Date: 2026-12-29

## Problem

The validator rejected a complete record from a generically named client solely because
its name was outside the fixed vendor pair. The same retained correctness, trigger, safety
and provenance checks accepted the named pair. Client names do not establish compatibility;
the recorded behavior does.

## Decision

Release qualification requires evidence from at least one compatible client, identified by
name, client version and model. No vendor, provider account or particular model is required.
Every client declared in a record completes the full rehearsal. A quota or availability
limit of another client creates no release dependency.

The rehearsal keeps three fresh skilled attempts paired with three fresh baseline attempts
for every correctness case, the required compiler modes and language levels, trigger cases,
independent transcript review, safety judgments and immutable compiler, skill and source
provenance. Runs name a declared client. Empty or duplicate client identities are refused.

G-137 reports at least three complete, distinct rounds with identical tool versions for each
client and model it compares. An unmeasured client is outside that result. Named client
commands and installation adapters are examples, not acceptance requirements. Skill
discovery is established from the client's own recorded evidence rather than one vendor's
transcript format.

This replaces the named Codex and Claude Code pair in the release rehearsal instructions.
The portable skill and the CLI remain usable independently of either client.

## Revisit if

A retained failure across clients demonstrates a necessary behavioral requirement that the
rehearsal misses. Add that requirement for compatible clients rather than a vendor name.

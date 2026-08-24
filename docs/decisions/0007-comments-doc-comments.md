# ADR-0007: `//` Comments + `///` Doc Comments

- Status: accepted
- Date: 2026-08-23

## Problem
The draft never specified comment syntax.

## Decision
`//` line comments; `///` doc comments that attach to the following item and are retained
in the compiler's program model (rendered by `wzi doc`, shown on IDE hover, served
through the compiler query API). No block comments in v0.1. `#` stays free for possible
future attribute/directive syntax.

## Rationale
Fits the brace-based syntax family; `///` gives documentation a machine-readable home,
which the AI-first tooling story requires. Chosen by the language owner.

## Revisit if
Block comments get added only if corpus editing pain demands them; nothing else here is
expected to move.

---
title: Reference
description: The exact current rules for the language, the wzi commands, diagnostics, the standard library, effects, authority, bytecode, and tooling.
sidebar:
  order: 1
---

Use these pages for exact language rules, tool commands, and architectural contracts.
Design pages also describe accepted work that is not implemented; each names its boundary:

- [Language specification](./spec/): the normative rules for syntax and semantics, in
  thirteen chapters.
- [CLI reference](./cli/): every `wzi` command, pinned to `wzi --help` by a test.
- [Diagnostics](./diagnostics/): human, JSON, and SARIF output, fix-its, and
  explanations.
- [Standard library](./standard-library/): the prelude and the five host modules.
- [Effects](./effects/): the design behind `uses` clauses and what is not built yet.
- [Capabilities](./capabilities/): what the compiler reports, what a launch enforces,
  and what the root capability does not yet do.
- [Tooling](./tooling/): the `wzi` commands as designed, the query service, and
  distribution.
- [Portable bytecode](./portable-bytecode/): the closed scalar contract that `wzi build`
  emits and `wizrun` executes.

Where a design page and an accepted decision disagree, the decision wins. What is built
today is stated on the [status page](../project/status/); what is planned is on the
[roadmap](../project/roadmap/).

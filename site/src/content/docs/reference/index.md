---
title: Reference
description: The language specification, the wzi commands, diagnostics, the standard library and launch authority.
sidebar:
  order: 1
---

- [Language specification](./spec/): the normative rules, in fifteen chapters.
- [CLI reference](./cli/): every `wzi` command and flag.
- [Diagnostics](./diagnostics/): human, JSON and SARIF output, fixes and explanations.
- [Standard library](./standard-library/): the prelude and the modules, with the
  [prelude inventory](./spec/prelude-inventory/) of every signature.
- [Authority and launch grants](./authority/): `wzi capabilities`, `--allow`, the root
  capability and native grants.
- [Security model](./security-model/): what is reported, checked and enforced, and what
  is not, including any operating-system sandbox.

Where a page and an [accepted decision](../design/decisions/) differ, the decision wins.

---
title: Reference
description: The language specification, the wzi commands, diagnostics, the standard library and launch authority.
sidebar:
  order: 1
---

- [Language specification](./spec/): the normative rules in fifteen chapters, and the design
  for actors in chapter 16.
- [CLI reference](./cli/): every `wzi` command and the options that matter most.
- [Diagnostics](./diagnostics/): human, JSON and SARIF output, fixes and explanations.
- [Standard library](./standard-library/): the prelude and the modules, with the
  [prelude inventory](./spec/prelude-inventory/) of every signature.
- [Authority and launch grants](./authority/): `wzi capabilities`, `--allow`, the root
  capability and native grants.
- [Security model](./security-model/): what is reported, checked and enforced, and where to
  add operating-system isolation.

Where a page and an [accepted decision](../design/decisions/) differ, the decision wins.

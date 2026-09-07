---
title: Concepts
description: The mechanisms behind Wizzy's guarantees, each explained with an example and its tradeoffs.
sidebar:
  order: 1
---

These pages explain how a mechanism works and why it was chosen. The
[specification](../reference/spec/) and the [accepted decisions](../design/decisions/)
are the rules; where a concept page and a rule differ, the rule wins.

- [Value semantics](./value-semantics/): why assigning a value never creates an alias,
  and how the compiler makes copies cheap.
- [Authority](./authority/): the layered capability model that connects `uses` clauses,
  compiler inference, launch flags, and the planned package boundary.
- [Resources](./resources/): the `resource` keyword, which makes a type's single owner
  and its cleanup part of its public contract.
- [Colorless concurrency](./colorless-concurrency/): green tasks without `async`, and
  what a scope guarantees on failure.
- [The compiler is a service](./compiler-as-service/): one query model behind the CLI,
  the editor, and agent tools.
- [Memory model](./memory-model/): compiler-inserted reference counting, in-place reuse,
  and why the ordinary heap has no cycles.

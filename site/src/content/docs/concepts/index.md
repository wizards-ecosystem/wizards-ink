---
title: Concepts
description: The ideas that connect Wizzy's readable source to its compiler and runtime guarantees.
sidebar:
  order: 1
---

- [Value semantics](./value-semantics/) keeps ordinary values from sharing mutation.
- [Authority](./authority/) connects `uses`, compiler inference, and the future package boundary.
- [Resources](./resources/) makes one structural owner part of a type's public contract.
- [Colorless concurrency](./colorless-concurrency/) keeps suspension out of function coloring.
- [The compiler is a service](./compiler-as-service/) gives tools one query-owned truth.
- [Memory model](./memory-model/) explains copy-on-write values, reuse, and deferred cleanup.

These pages explain the model. The [specification](../reference/spec/) and
[decisions](../design/decisions/) remain language law.

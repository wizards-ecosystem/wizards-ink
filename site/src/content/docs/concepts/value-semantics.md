---
title: Value semantics
description: Understand copying, visible mutation, inout, and the optimized reference-counted representation.
sidebar:
  order: 2
---

Ordinary Wizzy values behave as independent values. Assigning a list or struct does not
create mutation at a distance. The runtime can share representation while it is safe, then
copy on write when a mutation needs uniqueness.

`let` binds an unchanging name. `var` allows the binding to change. A function that updates
the caller's place declares `inout`, and the call writes `&place`:

```wzi
fn add(value: inout Int, amount: Int) {
    value += amount
}

var total = 40
add(&total, 2)
```

This model lets the compiler perform last-use moves, in-place reuse, and path updates
without changing source semantics. `wzi explain-memory` reports decisions but does not
claim to prove every allocation optimal. Structural `resource` types add uniqueness as a
public type property and therefore have stricter move rules.

Read the canonical [memory model](../memory-model/) and [resource model](../resources/).

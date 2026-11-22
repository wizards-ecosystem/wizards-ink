---
title: Value semantics
description: Assigning or passing a value gives the receiver its own copy; inout is the one way to mutate through a call, and the runtime keeps the copies cheap.
sidebar:
  order: 2
---

Every ordinary Wizzy value, from `Int` to a `List` of structs, behaves as an independent
value. Assigning it, passing it to a function, or returning it gives the receiver its own
copy, so a later mutation is never visible through another name:

```wzi
var a = [1, 2, 3]
let b = a
a.push(4)
print("{b.len()}")    // 3
```

`let` binds a name that never changes; `var` allows reassignment and mutation. Because
nothing else can see a `var` while it changes, there is no way to create shared mutable
state by accident.

## Mutating through a call

A function that needs to update the caller's variable declares the parameter `inout`, and
the caller passes the place with `&`:

```wzi
fn add(value: inout Int, amount: Int) {
    value += amount
}

var total = 40
add(&total, 2)
```

Both ends are explicit, so a reader can see which calls change which variables. The
argument must be a `var` or a path into one (`&party.members[i]`), and the compiler
rejects two overlapping `inout` arguments in one call. Semantically the value is copied
in and written back when the call returns; the implementation passes a pointer.

## Why the copies are cheap

The copy is semantic, not physical. Storage is shared until a mutation needs a
private copy, and the compiler's uniqueness analysis removes even that copy when it can
prove that only one name holds the value. The same analysis turns a last use into a move
and a rebuild-after-update into an in-place update. None of this changes what a program
means: `wzi explain-memory` shows which decisions the engine made, and the
[memory model](../../design/memory/) page describes the engine.

## The one exception: resources

A type declared `resource` gives up copying on purpose. Passing it by value moves it, and
using it after the move is a compile error, because a file handle or a transaction has one
owner in the world. A parameter declared `read`, as in
`fn count(handles: read List<Handle>) -> Int`, borrows the value for the call instead and
leaves it with the caller; the prelude's queries such as `len`, `contains_key`, and
`is_some` take their receiver that way, so `handles.len()` closes nothing.
[Resources](../../design/resources/) explains that contract.

---
title: Frequently asked questions
description: Short answers about what Wizzy is for, what works today, why it has no garbage collector, lifetimes or async, how it relates to prior languages, and whether it is ready for production.
sidebar:
  order: 1
---

Short answers to the questions people ask first, each linked to the page that owns the
detail.

## What is Wizzy for?

Wizzy is an experimental language for durable backend and userland software. It moves
mechanically checkable reasoning into the compiler while keeping the source small: values
copy instead of aliasing, tasks stay inside the scope that started them, every function's
effects are inferred and checked, and `wzi run` refuses a program that needs more authority
than you grant. The [vision](../../design/vision/#the-thesis) states the thesis and where
each mechanism comes from.

## What works today?

The compiler, the bytecode VM behind `wzi run` and `wzi test`, the formatter, the language
server and the package tools work. `wzi build` produces standalone
native executables on x86-64 Linux. Packages resolve against a directory registry on your
own disk; nothing fetches packages over a network. [GitHub Releases](https://github.com/wizards-ecosystem/wizards-ink/releases) lists every published version, the
latest milestone is held on one Linux host, and [project status](../status/) lists the known
limitations. The [language tour](../../learn/writing-wizzy/) shows the language through
programs from the compiler's test corpus.

## Is it ready for production?

No. Wizzy is experimental. Source compatibility between development commits
is not promised ([versioning](../versioning/)), there is no operating-system sandbox
([security model](../../reference/security-model/)), and the scheduler runs on one host
thread.

## Why is there no garbage collector?

Memory is reclaimed by reference counts the compiler inserts and then removes where it can.
One count answers both when a value can be freed and whether it is the only reference, which
lets a copy-on-write value be updated in place. A value is released at a point the compiled
program fixes, not on a collector's schedule, so there are no collector pauses. The cost is
that the ordinary heap stays acyclic: there is no cycle collector, and data with identity,
such as a graph with cycles, lives in a graph domain (`Arena` and `Graph`).
[Memory management](../../design/memory/) records the decision and the alternatives it
rejected.

## Why are there no lifetime annotations?

Wizzy has no reference types. Assigning or passing a value copies it, so two names never
share a value one of them can change. A parameter the function changes is written
`name: inout T` and marked `&` at the call, and the compiler refuses two overlapping
`inout` uses; this is `tested` on the VM and the native tier
([value semantics](../../concepts/value-semantics/)). With no references there is no
lifetime to write. Wizzy is designed and checked for memory safety at its language boundary,
without lifetime syntax, at the evidence class `implemented`: no independent audit or
machine-checked proof exists, native code you call is outside that boundary, and
[project status](../status/#known-defects-and-limitations) lists the known defects.

## Why is there no async or await?

Any function may wait, and nothing is marked. Tasks are green tasks the runtime schedules,
started with `spawn` inside a `scope`. Marking functions `async` spreads to every caller
once one function starts to wait; instead the compiler infers which functions can suspend
and gives that fact to tools. [Colorless concurrency](../../design/concurrency/) explains
the design, and the [structured concurrency guide](../../guides/structured-concurrency/)
shows it in use.

## How does Wizzy relate to Rust, Go, Koka and other languages?

None of Wizzy's mechanisms is new. Koka demonstrates effect typing; Austral and other linear
or capability-oriented systems demonstrate authority and ownership; Rust, Vale and Pony
explore memory safety and ownership tradeoffs; Go and structured-concurrency libraries
demonstrate direct concurrency; language servers and compiler databases demonstrate
query-based tooling. Wizzy's case is that these mechanisms can form one readable system with
one mechanism per job. [Compare](../../compare/) runs the same task in Wizzy, Go and Rust
and says what it does not measure.

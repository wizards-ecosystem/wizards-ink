---
title: Frequently asked questions
description: Short answers about what Wizzy is for, what the toolchain includes, how to get it, why it has no garbage collector, lifetimes or async, and how it relates to prior languages.
sidebar:
  order: 1
---

Short answers to the questions people ask first, each linked to the page that owns the
detail.

## What is Wizzy for?

Wizzy is a programming language for durable backend and userland software. The compiler
carries the mechanically checkable reasoning, and the source stays small: values
copy instead of aliasing, tasks stay inside the scope that started them, every function's
effects are inferred and checked, and `wzi run` refuses a program that needs more authority
than you grant. The [vision](../../design/vision/#the-thesis) states the thesis and where
each mechanism comes from.

## What does the toolchain include?

One binary, `wzi`, holds the compiler, the bytecode VM behind `wzi run` and `wzi test`, the
formatter, the package tools, the language server and an MCP server for coding agents.
`wzi build` produces standalone native executables on x86-64 Linux. Packages resolve against a
directory registry on your own disk, and a locked project rebuilds offline. The
[language tour](../../learn/writing-wizzy/) shows the language through programs from the
compiler's test corpus, and the [CLI reference](../../reference/cli/) lists every command.

## How do I get it?

Build it from source: clone the repository and run `cargo install --path crates/wzi --locked`.
[Installation](../../learn/installation/) gives the steps for each system, and
[Your first project](../../learn/first-project/) goes from `wzi new` to a tested program.

## How does Wizzy handle compatibility?

A package names the language level that reads its source and the oldest toolchain that builds
it, and `wzi fix --to <level>` moves it between levels.
[Versioning and compatibility](../versioning/) states what each stage promises.

## Why is there no garbage collector?

Memory is reclaimed by reference counts the compiler inserts and then removes where it can.
One count answers both when a value can be freed and whether it is the only reference, which
lets a copy-on-write value be updated in place. A value is released at a point the compiled
program fixes, not on a collector's schedule, so there are no collector pauses. The ordinary
heap is acyclic by design, and data with identity, such as a graph with cycles, lives in a
graph domain (`Arena` and `Graph`).
[Memory management](../../design/memory/) records the decision and the alternatives it
rejected.

## Why are there no lifetime annotations?

Wizzy has no reference types. Assigning or passing a value copies it, so two names never
share a value one of them can change. A parameter the function changes is written
`name: inout T` and marked `&` at the call, and the compiler refuses two overlapping
`inout` uses; this is `tested` on the VM and the native tier
([value semantics](../../concepts/value-semantics/)). With no references there is no
lifetime to write. Wizzy is designed and checked for memory safety at its language boundary,
without lifetime syntax (`implemented`); native code you call runs outside that boundary.

## Why is there no async or await?

Any function may wait, and nothing is marked. Tasks are green tasks the runtime schedules,
started with `spawn` inside a `scope`. Marking functions `async` spreads to every caller
once one function starts to wait; instead the compiler infers which functions can suspend
and gives that fact to tools. [Colorless concurrency](../../design/concurrency/) explains
the design, and the [structured concurrency guide](../../guides/structured-concurrency/)
shows it in use.

## How does Wizzy relate to Rust, Go, Koka and other languages?

Wizzy combines proven mechanisms into one system. Koka demonstrates effect typing; Austral and other linear
or capability-oriented systems demonstrate authority and ownership; Rust, Vale and Pony
explore memory safety and ownership tradeoffs; Go and structured-concurrency libraries
demonstrate direct concurrency; language servers and compiler databases demonstrate
query-based tooling. Wizzy brings these together in one readable language with one mechanism
per job. [Compare](../../compare/) runs the same task in Wizzy, Go and Rust.

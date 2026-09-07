---
title: Guides
description: How to test, read files and the environment, run tasks, connect an editor, and query the compiler with the current toolchain.
sidebar:
  order: 1
---

Each guide covers one task you can complete with the current source build:

- [Testing](./testing/): run test blocks, filter them, and get JSON results.
- [Files and environment](./files-and-environment/): read files and program arguments
  with the authority the program declares.
- [Structured concurrency](./structured-concurrency/): start tasks inside a scope and
  join them.
- [Editor setup](./editor-setup/): connect an editor to `wzi lsp`.
- [Language Server Protocol](./lsp/): what the server answers today and where it stops.
- [Compiler queries for agents](./agents/): give a coding agent the compiler through
  `wzi serve` or `wzi mcp`.

There is no package guide because Wizzy has no package system yet. A feature that is not
built does not get a guide.

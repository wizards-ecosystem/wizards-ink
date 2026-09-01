---
title: Diagnostics
description: Human, JSON, SARIF, fix-it, and explanation surfaces from the Wizzy compiler.
sidebar:
  order: 3
---

Diagnostics have machine-readable codes, source spans, severity, labels, and fix-its. The human
renderer is for terminals; tools should consume structured output rather than scrape it.

```sh
wzi check src/main.wzi
wzi check --format json src/main.wzi
wzi check --format sarif src/main.wzi
wzi explain missing-effect
```

`--deny-warnings` makes warnings fail the command. A typed hole is intentionally a warning
while editing and therefore fails a warning-denied CI gate. Machine-applicable edits can be
applied through `wzi fix`; semantic rename and negotiated editor edits use the same
validated transaction model.

JSON and SARIF output are interfaces, not alternate diagnostic engines. LSP, MCP, and the
JSON-line service query the same compiler database. See [compiler queries](../../concepts/compiler-as-service/).

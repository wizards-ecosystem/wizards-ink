---
title: Language Server Protocol
description: Understand the shipped stdio LSP surface and its current integration boundary.
sidebar:
  order: 6
---

`wzi lsp` maps its supported editor operations into the compiler's shared query engine. It
serves the tested protocol surface over stdin/stdout and keeps editor buffers as first-class
program input.

Current capabilities include diagnostics, hover, go-to-definition, completion, formatting,
and rename/edit negotiation. Structured diagnostic data comes from the same model used by
`wzi check --format json` and SARIF output.

The server is not a polished editor product yet. There is no marketplace installation,
multi-editor compatibility promise, or project-scale latency guarantee. Protocol tests in
the repository define the held surface.

For the underlying model, read [The compiler is a service](../../concepts/compiler-as-service/).

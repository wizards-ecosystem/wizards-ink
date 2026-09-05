---
title: Editor setup
description: Connect a generic LSP client to the current source-built wzi language server.
sidebar:
  order: 5
---

Wizzy ships an LSP server over stdio:

```sh
wzi lsp
```

Configure a generic LSP client to launch the absolute path to your source-built `wzi`
binary with the single argument `lsp` for `.wzi` files. The tested server surface includes
diagnostics, hover, definition, completion, formatting, and negotiated edits.

There is no released editor extension or marketplace package today. Treat editor
configuration as contributor setup, and keep the binary and source checkout at the same
revision. If the process exits, inspect stderr and reproduce the issue with `wzi check`
before filing a compiler defect.

The official extension is deferred until Wizzy 1.0. It will be a thin client published to
the VS Code Marketplace and Open VSX: declarative highlighting plus `wzi lsp`, with no
bundled or downloaded compiler. It will resolve an explicit `wizzy.server.path` first and
then `wzi` on `PATH`, verify the project toolchain version, and start the executable server
only in trusted workspaces. Until that compatibility and cross-platform matrix is held,
manual LSP configuration is the supported path.

See [LSP behavior](../lsp/) and the canonical [tooling design](../../reference/tooling/).

---
title: Editor setup
description: Point a generic Language Server Protocol client at your source-built wzi binary.
sidebar:
  order: 5
---

Wizzy's language server is the `wzi` binary itself, started with one argument:

```sh
wzi lsp
```

It speaks the Language Server Protocol over standard input and output and needs no
configuration file. To use it:

1. Build `wzi` from source ([Installation](../../learn/installation/)).
2. In your editor's generic LSP client, register a server for `.wzi` files whose command
   is the absolute path to that binary with the single argument `lsp`.
3. Keep the binary and your source checkout at the same revision. The server's answers
   come from the compiler it was built with.

The server provides diagnostics, hover, go-to-definition, completion, formatting, and
rename edits; [Language Server Protocol](../lsp/) describes that surface and its limits.

There is no released editor extension or marketplace package. Configure a generic LSP
client manually; [Tooling](../../reference/tooling/#editor-integrations) owns the
planned extension contract.

If the server exits, read its standard error, then reproduce the problem with `wzi check`
on the same file before reporting a compiler defect.

---
title: Language Server Protocol
description: Compiler diagnostics, editor operations, buffer updates, and capability negotiation in wzi lsp.
sidebar:
  order: 6
---

`wzi lsp` serves the Language Server Protocol over standard input and output. It answers
diagnostics, hover, go-to-definition, find references, completion, formatting, rename, and quick fixes.
An open buffer supplies the editor's current text, including unsaved edits. Closing
it restores the saved file as input. An untitled document is a standalone input.

Every answer comes from the same compiler model that `wzi check` uses. An editor
diagnostic shows the code and message from that model, with positions translated to
the editor protocol's UTF-16 columns. Quick fixes carry only machine-applicable
edits. Semantic rename prepares project-wide edits for the editor to apply.
Find references returns resolved uses across a loaded project and includes declarations
when the editor requests them. Open the project's root to include reverse uses from
files that the selected file does not import.

The server negotiates what it sends: it publishes document versions, chooses the edit
representation the client advertises, and validates positions before querying. It
honors `$/cancelRequest` for the request in flight or one still queued.

An edit reuses the results of definitions it did not affect.

To connect an editor, follow [Editor setup](../editor-setup/). The query model behind the
server is described in [The compiler is a service](../../concepts/compiler-as-service/).

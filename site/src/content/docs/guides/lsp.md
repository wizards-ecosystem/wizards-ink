---
title: Language Server Protocol
description: What wzi lsp answers today, where its answers come from, and what it does not promise yet.
sidebar:
  order: 6
---

`wzi lsp` serves the Language Server Protocol over standard input and output. It answers
diagnostics, hover, go-to-definition, completion, formatting, and rename, and it treats
an editor's open buffers as program inputs: an unsaved edit is checked as if it were on
disk, and closing a buffer restores the file.

Every answer comes from the same compiler model that `wzi check` uses. A diagnostic in
the editor is the same structured object that `wzi check --format json` prints, and a
rename is the same project-wide semantic transaction that `wzi fix` applies.

The server negotiates what it sends: it publishes document versions, chooses the edit
representation the client advertises, and validates positions before querying. It
honors `$/cancelRequest` for the request in flight or one still queued.

What it does not promise: there is no marketplace installation, no compatibility promise
across editors, and no latency guarantee on large projects. An edit reuses the results of
definitions it did not affect, and the measured latency belongs to one named machine and
workload ([status](../../project/status/)). The protocol tests in the repository define the held
surface.

To connect an editor, follow [Editor setup](../editor-setup/). The query model behind the
server is described in [The compiler is a service](../../concepts/compiler-as-service/).

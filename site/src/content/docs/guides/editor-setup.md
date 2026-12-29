---
title: Editor setup
description: Install the Wizzy extension for Visual Studio Code, or configure another editor to start wzi lsp.
sidebar:
  order: 5
---

The Visual Studio Code extension colors `.wzi` files and starts `wzi lsp` for
live diagnostics, hover, completion, go-to-definition, find references, formatting, and rename.
[Install the wzi binary](../../learn/installation/) from the same checkout as the extension.

## Install in Visual Studio Code

Use VS Code 1.145 or later, Node.js 22.20 or later, and pnpm 11.25.0.
With `code` on your `PATH`, run this command from the repository root.

```sh
pnpm --dir editors/vscode run install-extension
```

The command installs the locked dependencies, builds `wizzy.vsix` and installs it in VS Code.
Reload VS Code and open a `.wzi` file
in a trusted workspace. The status bar names the language **Wizzy**. The language
status menu shows whether the server is running.

## Understand a diagnostic

Follow the [type error exercise](../../learn/first-project/#repair-a-type-error).
In the editor, leave the file unsaved to see the `type-mismatch` diagnostic in
**Problems**. Put the cursor on the marked range and run **Wizzy: Explain Diagnostic**
from the Command Palette. **Output → Wizzy** displays the same explanation as
`wzi explain type-mismatch`. Use **Quick Fix** for diagnostics that offer a
machine-applicable edit.

To try a standalone buffer before naming a file, create an untitled editor and set
its language mode to **Wizzy**. Save in your project to check it with the project's imports.

## When the server does not start

- Restricted Mode runs highlighting. Trust the workspace to start the server.
- Run `wzi --version` in a terminal. If VS Code cannot start the same binary, set
  `wizzy.server.path` to its absolute path. An empty setting uses the editor's `PATH`.
- Run **Wizzy: Show Language Server Output** to see the attempted command and its errors.
  **Wizzy: Restart Language Server** restarts it after you reinstall `wzi`. Changing
  `wizzy.server.path` also restarts it.

## Other editors

Register `wzi lsp` as the command for `.wzi` files in your editor's
[Language Server Protocol](../lsp/) client. Use the absolute path to `wzi` if the
editor lacks it on `PATH`. The protocol runs over standard input and output.
Editors that support TextMate highlighting can load
`editors/vscode/syntaxes/wzi.tmLanguage.json`.

---
title: Editor setup
description: Install the Wizzy extension for Visual Studio Code, or point another editor's language client at wzi lsp.
sidebar:
  order: 5
---

Wizzy's editor support has two parts: a TextMate grammar that colors `.wzi` files, and the
language server, which is the `wzi` binary started as `wzi lsp`. The Visual Studio Code
extension carries the grammar and starts the server for you. Other editors use their own
generic Language Server Protocol client.

Both need `wzi` built from the same checkout ([Installation](../../learn/installation/)).
The server's answers come from the compiler it was built with, so rerun
`cargo install --path crates/wzi --locked` after you pull.

## Visual Studio Code

The extension is not on the Visual Studio Marketplace. Build it from the repository with
Node.js 22 or later and pnpm. From the repository root:

```sh
cd editors/vscode
pnpm install
pnpm package
code --install-extension wizzy.vsix
```

`pnpm package` ends with `DONE  Packaged: wizzy.vsix`, and the last command prints
`Extension 'wizzy.vsix' was successfully installed.` Reload the window, then open any
`.wzi` file: it is highlighted, and the status bar names the language **Wizzy**.

The extension starts `wzi lsp` when you open a `.wzi` file in a trusted workspace. The
server provides:

- diagnostics as you type, the same ones `wzi check` reports;
- hover, go-to-definition and completion;
- **Format Document**, with the formatter `wzi fmt` uses;
- **Rename Symbol** across the project.

In an untrusted workspace (Restricted Mode) only highlighting runs. Trusting the
workspace starts the server.

| Setting             | Default | Effect                                                           |
| ------------------- | ------- | ---------------------------------------------------------------- |
| `wizzy.server.path` | empty   | Absolute path to the `wzi` binary. Empty runs `wzi` from `PATH`. |

The command **Wizzy: Restart Language Server** restarts the server, for example after
you reinstall `wzi`. Changing `wizzy.server.path` restarts it too.

To update the extension, pull, then run the last two commands again.

### When the server does not start

If the extension cannot launch `wzi`, it shows
`Wizzy client: couldn't create connection to server.`, and the **Output** panel under
**Wizzy** names the command that failed. Run `wzi --version` in a terminal. If that fails, finish
[Installation](../../learn/installation/). If it works in a terminal but not in the
editor, the editor was started with a different `PATH`. Set `wizzy.server.path` to the
binary's absolute path, for example `C:\Users\you\.cargo\bin\wzi.exe` or
`/home/you/.cargo/bin/wzi`.

If the server stops while it runs, the editor restarts it up to four times within three
minutes. After that it stays stopped and shows an error. The server's
standard error is in the **Output** panel under **Wizzy**. Reproduce the problem with
`wzi check` on the same file before reporting a compiler defect.

## Other editors

Register a language server for `.wzi` files in your editor's generic LSP client. The
command is the absolute path to `wzi`, with the single argument `lsp`. The server speaks
the protocol over standard input and output and needs no configuration file. For
highlighting, editors that read TextMate grammars can load
`editors/vscode/syntaxes/wzi.tmLanguage.json`.

[Language Server Protocol](../lsp/) describes what the server answers and where it stops.

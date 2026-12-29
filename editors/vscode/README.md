# Wizzy for Visual Studio Code

Open a `.wzi` file for highlighting and live compiler diagnostics. The extension uses
`wzi lsp` for hover, completion, definitions, references, formatting, rename, and compiler quick
fixes. Set an untitled buffer's language mode to **Wizzy** to try a standalone program.

## Build and install

Build and install `wzi` from the same checkout, as shown in the
[installation guide](../../site/src/content/docs/learn/installation.md). Use VS Code 1.145
or later, Node.js 22.20 or later, and pnpm 11.25.0.
With `code` on your `PATH`, run this command from the repository root.

```sh
pnpm --dir editors/vscode run install-extension
```

The command installs the locked dependencies, builds `wizzy.vsix` and installs it in VS Code.
Reload VS Code and open a `.wzi` file.
The language status menu shows the name and version reported by the running server.
If its release differs from the extension’s, check `wizzy.server.path`.

## Explain a diagnostic

Put the cursor on a Wizzy diagnostic and run **Wizzy: Explain Diagnostic**.
**Output → Wizzy** shows the compiler's longer explanation when one is available.

## Connect the server

Highlighting works in Restricted Mode. The server starts in a trusted workspace.
Set `wizzy.server.path` to the binary's absolute path if VS Code cannot find `wzi`
on its `PATH`. Use **Wizzy: Show Language Server Output** to see startup errors or
**Wizzy: Restart Language Server** after reinstalling the binary.

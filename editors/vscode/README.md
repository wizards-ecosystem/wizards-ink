# Wizzy for Visual Studio Code

Syntax highlighting for `.wzi` files and a client for `wzi lsp`: diagnostics as you type,
hover, go-to-definition, completion, formatting, and rename. The extension bundles no
compiler; it starts the `wzi` you built.

## Build and install

From this directory, with Node 22 and pnpm:

```sh
pnpm install
pnpm package
code --install-extension wizzy.vsix
```

Highlighting works in any workspace. The language server starts only in a trusted
workspace, and uses `wzi` on `PATH` unless the `wizzy.server.path` setting names a binary.
**Wizzy: Restart Language Server** restarts it after you rebuild `wzi`.

The site's [editor setup guide](../../site/src/content/docs/guides/editor-setup.md)
covers other editors and what to do when the server fails.

## Layout

- `src/extension.ts`: the language client.
- `syntaxes/wzi.tmLanguage.json`: the TextMate grammar. The site uses it too for code blocks.
- `language-configuration.json`: comments, brackets, and `///` continuation.
- `highlighting.wzi`: a sample that exercises the grammar.

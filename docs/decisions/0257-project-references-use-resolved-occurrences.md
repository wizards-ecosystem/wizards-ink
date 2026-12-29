# ADR-0257: Find references uses resolved project occurrences

- Status: accepted
- Date: 2026-12-28
- Extends: [ADR-0075](0075-naming-grammar-and-semantic-renames.md) (semantic identity graph)

## Problem

An editor can jump to a definition but cannot ask for its uses. Equal text includes unrelated local bindings, overloads, fields and comments. Opening one file cannot reveal reverse uses from files it does not import.

## Program

A project declares `double` in one module and calls it from another. Find references at the call returns the call and, when requested, the declaration. A same-spelled local variable is absent. Uses of an imported type through a local alias appear under the type's references. A file opened without its project reports that its references are incomplete.

## Decision

The compiler query selects the resolved identity under the cursor from the same semantic occurrences as rename. It follows import bindings to their resolved type, interface or module target and returns all locations across the loaded project in deterministic order. The selected identity's declaration is included only when the caller requests it; an import alias's declaration is a use of the target. The query requires a complete project session. An unbound cursor returns an empty list. Each location retains the source spelling and UTF-16 conversion happens at the LSP boundary. The server advertises and handles the [Language Server Protocol 3.17 references request](https://github.com/microsoft/language-server-protocol/blob/gh-pages/_specifications/lsp/3.17/language/references.md) with its `context.includeDeclaration` flag.

## Rejected

Text search confuses different symbols. Collecting from an entry file and its forward imports misses reverse uses. Simulating a rename adds edit validation and rewriting to a read-only query.

## Interactions

The occurrence graph remains the owner of resolution, including import bindings, shorthand fields and overloads. References do not change source or rename's edit transactions.

## Migration status

No source, image or project migration.

## Acceptance

A project LSP request returns uses across files, follows an imported type alias and honors `includeDeclaration`. Shadowed names stay separate, the locations use UTF-16 positions, and loose-file requests refuse to claim project completeness.

## Rationale

The compiler already resolves every occurrence for semantic rename. Reusing that graph gives editor navigation the same identity semantics as edits while keeping the query read-only.

## Revisit if

The compiler acquires an incremental reverse occurrence index that preserves the same identities and complete-project guarantee.

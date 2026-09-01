# ADR-0102: Editor Buffers Are Program Inputs

- Status: accepted
- Date: 2026-08-30
- Extends: [ADR-0075](0075-naming-grammar-and-semantic-renames.md)

## Problem

The persistent service used to edit whichever checked session happened to contain a file.
That was not a program update. Editing an entry could change its import graph without
loading the new graph; editing a module shared by two open entries updated only one; and
closing a module could discard an entry that was still open. A project could not see a new
unsaved module at all.

File identity was also guessed independently by frontends. Lowercasing every path made two
different Unix files equal, while treating a non-file URI as a path could manufacture a
`file:///` identity the editor never sent.

These failures are dangerous because the resulting answers remain plausible. A compiler
service must not answer from a stale but well-formed program.

## Decision

**An editor-held buffer is an authoritative source input to every open program that can
contain it.** The service owns one buffer table and a separate set of program targets:
loose entry files, project roots, and virtual documents.

- Opening or changing a buffer rebuilds the complete affected entry/project from its
  target, preferring every open buffer to disk. Imports are rediscovered, shared modules
  update every affected program, and unsaved files directly under a project's `src/` or
  `tests/` directory participate as modules.
- A refresh is transactional across affected programs. Every replacement session is
  loaded and checked before any current session is replaced. If loading fails, the buffer
  mutation is rolled back and the frontend reports the failure; no query observes a mix of
  old and new programs.
- Closing a buffer removes only a loose or virtual program anchored by that document. An
  open project has its own lifetime. Every remaining program is rebuilt without the
  buffer, which either restores the saved file or removes an unsaved module.
- A rebuilt session retains a file's revision stamp when its source is unchanged and
  increments it exactly once when the source changes. Newly discovered files start at
  revision zero.

File identity has one compiler-owned rule. Non-file document URIs are opaque,
case-sensitive identities and are preserved byte-for-byte. Filesystem paths follow the
host platform: Windows comparison normalizes separators and ASCII case; Unix preserves
separator spelling and case. A leading relative `./` is insignificant on either host.
Virtual identifiers never receive module-filename diagnostics.

## Rationale

Rechecking one syntax tree is insufficient because imports and project membership are
properties of the program, not the edited file. Rebuilding the affected target keeps one
loader and one checker path for CLI, JSON-RPC, LSP, and MCP. The compiler's incremental
query spine may make that rebuild selective internally; the observable contract remains a
whole coherent revision.

A global buffer table matches editor semantics: there is one current unsaved text for a
document, even when several roots include it. Keeping program targets separate from open
documents avoids coupling workspace lifetime to tab lifetime.

Canonicalizing through the host filesystem was rejected as the identity rule. Unsaved
paths do not exist yet, canonicalization can fail, and resolving symlinks would make
identity depend on ambient filesystem state. The platform-aware lexical rule is stable for
saved and unsaved documents alike.

## Revisit if

Projects admit nested module trees or overlapping workspace roots. The target-membership
predicate will then need the module-layout decision, but buffers remain authoritative and
multi-program publication remains transactional.

# 08. Lint suppressions and platform coverage

Severity: low. Neither item blocks. Both are cheap and both are the kind of thing
that is much harder to fix later than now.

## F8.1 Three lint suppressions carry no reason

`crates/wizc/src/db/accounting.rs:671`, `:685` and `:737` each carry a bare
suppression:

```rust
#[allow(clippy::large_enum_variant)]
enum PreparedPhaseGroup { ... }
#[allow(clippy::large_enum_variant)]
enum PreparedIndexes { ... }
#[allow(clippy::large_enum_variant)]
enum PreparedBegin { ... }
```

The lint names a real cost: every value of the enum, including the small
variants, occupies the size of the largest one. In a module whose entire subject
is accounting for storage, silently accepting that cost is at least worth a
sentence.

Two acceptable resolutions:

- Box the large variant, which is the usual fix and removes the lint.
- Keep the layout and say why, using the `reason` field Rust 2024 supports and
  this repository already uses elsewhere:
  `#[allow(clippy::large_enum_variant, reason = "...")]`.

A suppression without a reason is a decision the next reader cannot recover from
the code, which is the specific thing the comment policy in `AGENTS.md` exists to
prevent.

Note the related item in [packet 01](01-gate-failures.md): a fourth site
suppresses `clippy::too_many_arguments` while a fifth triggers the same lint
unsuppressed and breaks the `-D warnings` gate. The change currently answers the
same lint question three different ways. Pick one.

Acceptance: every `#[allow]` added by this change carries a reason or is removed
by fixing the underlying cause.

## F8.2 New unsafe code that no local gate compiles

`crates/wizc/src/project/loading/access/directory/` adds 3,123 lines across
`unix.rs` (1,494) and `windows.rs` (1,580), carrying 27 `unsafe` blocks.

**This audit found no soundness defect in it.** The evidence:

- Every `unsafe` block has a `SAFETY` comment. The new workspace lints
  (`unsafe_op_in_unsafe_fn = "deny"`, `undocumented_unsafe_blocks = "deny"` in
  `Cargo.toml`) now require this, and the code satisfies them.
- The `SAFETY` comments are checkable rather than decorative. The macOS
  `F_GETPATH` call at `unix.rs:276` asserts that the buffer holds `PATH_MAX`
  initialised bytes; `ByteBuffer::grow` ends in `self.bytes.resize(next, 0)`
  (`unix.rs:491`), so the length and not merely the capacity satisfies it. The
  same check holds for `Scratch::grow`, which ends in `self.words.resize(next,
  0)`.
- Every raw call site checks its return value before use, and the FFI results
  flow into `EntryError::Io(std::io::Error::last_os_error())` rather than being
  assumed.
- Platform gating is complete: `linux`/`android`, `macos`, and a
  `not(any(...))` arm that returns `ErrorKind::Unsupported` instead of failing to
  compile.

The finding is about evidence, not correctness. `unix.rs` is 1,494 lines that a
Windows development machine never compiles, and the `F_GETPATH` path compiles
only on macOS. A green local run says nothing about either. The three-OS test
matrix in `.github/workflows/ci.yml` (line 71: `[ubuntu-latest, windows-latest,
macos-latest]`) is the only gate that covers this file, and it has not run on
this work yet.

Do not treat a local pass as coverage for this directory. Confirm the Ubuntu and
macOS legs before the change lands.

Acceptance: the three-OS matrix has passed on this change before it is committed.

## F8.3 One structural gap in the platform dispatch

`crates/wizc/src/project/loading/access/directory.rs` declares:

```rust
#[cfg(unix)]
#[path = "directory/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "directory/windows.rs"]
mod platform;
```

A target that is neither `unix` nor `windows` resolves no `platform` module at
all, so the failure is an unresolved-import cascade rather than a statement about
the platform. `unix.rs` already handles its own unsupported case gracefully with
a `not(any(...))` arm returning `ErrorKind::Unsupported`, so the intent is clearly
to fail informatively.

One `#[cfg(not(any(unix, windows)))] compile_error!("...")` makes the outer case
match that intent. This is latent today, since the workspace targets host
platforms and `x86_64-unknown-none` only for `wizrt` and `wizrt-target-witness`,
neither of which reaches this module.

Acceptance: optional. Fix it while the file is open, or record that host-only is
the intended constraint.

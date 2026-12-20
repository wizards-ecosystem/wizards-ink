# ADR-0242: std.fs answers canonical paths and std.io says whether a stream is a terminal

- Status: accepted
- Date: 2026-12-19
- Extends: [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (a path is
  resolved beneath the `Dir` that grants it),
  [ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md) (two gaps, each decided with its
  program)

## Problem

The project's command-line tools decide three things the standard library could not express. A
package command resolves a path dependency to the one directory it names before it compares two
of them. `wzi new` and `wzi init` resolve the parent of a directory that does not exist yet. A
command that would prompt asks first whether its input is a terminal. Each is a host call in the
Rust tools, and G-112 asks for those tools in Wizzy.

## Program

[a_canonical_path_follows_links_and_an_entry_keeps_its_last_name.wzi](../../crates/wizc/tests/programs/capabilities/a_canonical_path_follows_links_and_an_entry_keeps_its_last_name.wzi)
resolves files, links and a name that does not exist beneath a granted directory and on the
ambient host.
[a_link_out_of_a_granted_directory_is_refused_not_resolved.wzi](../../crates/wizc/tests/programs/capabilities/a_link_out_of_a_granted_directory_is_refused_not_resolved.wzi)
follows a link that leaves its directory and is denied.
[a_stream_is_a_terminal_only_where_the_host_says_so.wzi](../../crates/wizc/tests/programs/stdio/a_stream_is_a_terminal_only_where_the_host_says_so.wzi)
asks about each standard stream.

## Decision

```wzi no-parse
pub fn canonical(dir: fs.Dir, path: String) -> Result<String, fs.Error> uses fs.read
pub fn canonical_entry(dir: fs.Dir, path: String) -> Result<String, fs.Error> uses fs.read
pub fn canonical(path: String) -> Result<String, fs.Error> uses fs.read
pub fn canonical_entry(path: String) -> Result<String, fs.Error> uses fs.read

pub enum Stream { Input, Output, Error }
pub fn is_terminal(stream: io.Stream) -> Bool uses io
pub fn is_terminal(console: io.Console, stream: io.Stream) -> Bool uses io
```

1. **`canonical` follows every link and resolves every `.` and `..`.** Beneath a `Dir` the answer
   is the names below that directory joined by `/`, and `.` for the directory itself. It is a
   path the same `Dir` accepts, never a host path.
2. **`canonical_entry` resolves all but the last name** and keeps that name as written,
   unfollowed and not required to exist. It is what a tool needs before it creates something, or
   when the entry itself is the subject. A path that ends in `/`, `.` or `..` resolves whole.
3. **A resolution that leaves its `Dir` is `Denied`.** A link out of a granted directory is
   refused as every other request beneath it is. The answer never names something the program
   was not granted, so resolving cannot be used to learn what lies outside.
4. **The `Dir` form is one walk on every host.** It resolves one name at a time, takes a `..`
   after a link from where the link leads, follows at most 40 links and keeps each name in the
   case it was written. Simulation and a real host share that walk and differ only in how a name
   is looked up.
5. **The forms without a `Dir` answer an absolute host path and follow the host's rules.** They
   need ambient `fs.read`. A host whose names ignore case answers the case on disk, and Windows
   resolves a `..` as text before following a link in front of it.
6. **Errors are the ones `fs` already has.** A missing name is `NotFound`; a loop of links or a
   file where a directory belongs is `Other`; a name that is not UTF-8 is `Unsupported`.
7. **`is_terminal` describes the stream the run uses, under `io`.** Output a tool captures, as
   `wzi test` captures a test's, is never a terminal. Only `wzi run` and a built executable ask
   the host about their own streams. A simulated host answers `false` for every stream its world
   does not list under `terminals`.

## Rejected

- **One function with a flag for the last name.** The two answers are used at different moments,
  and a boolean at the call says nothing to a reader.
- **Answering a host path from the `Dir` form.** It would tell a program where its grant sits on
  the host, which the capability exists to withhold.
- **A normalising function that resolves `..` as text.** It names a different file than the host
  opens whenever a link sits in front of the `..`. A tool that compares two such paths compares
  the wrong things.
- **Terminal size, colour support or raw mode.** No tool here needs them, and each is a larger
  host surface than one yes or no.
- **`is_terminal` with no effect.** The answer is host state a program can branch on, so it
  carries the effect of the stream it describes.

## Interactions

- **Effects and authority:** `fs.read`, as `fs.stat` carries, and `io`. No new effect and no new
  capability.
- **Simulation and replay:** each call is one driver request, `fs-canonical` or `is-terminal`,
  recorded and replayed like the rest. The shared walk also made simulated `stat` and open agree
  with a real host where a file is followed by more names.
- **Native code and the oracle:** both serve the two requests.
- **Self-hosting:** the path and prompt decisions of G-112's tools can be written in Wizzy.
- **Memory, concurrency, component boundaries:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). Every name is an
addition.

## Acceptance

The three programs pass on the VM, as native code and as standalone executables on Linux. The
Windows paths are type-checked and have not been run: removing the `\\?\` prefix, the last names
the entry form refuses there, the walk through the host's confined lookups, and terminal
detection. macOS has been neither built nor run. No run here had a real terminal attached; every
stream was a pipe.

## Rationale

POSIX `realpath` is the meaning programmers expect from a canonical path, and its failure cases
are the ones `fs.Error` already names. Keeping the `Dir` form relative follows the rule cap-std
and WASI preview 2 share: a path is only ever meaningful beneath the handle that grants it.
Resolving a parent and keeping the last name is what a tool writes by hand around `realpath` when
its target may not exist yet; here it is the second function. Rust's `IsTerminal` and Go's
`term.IsTerminal` answer the same single question.

## Revisit if

- A tool needs the width of a terminal or whether it draws colour.
- Windows runs show the `Dir` form answering a name that is not on disk for a path ending in a
  dot or a space.
- A program resolves so many paths that one driver request a call shows in a measurement.

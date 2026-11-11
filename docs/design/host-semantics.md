# Host semantics

A Wizzy program sees the operating system only through the runtime driver, and every driver
answer is in one of three classes: Wizzy defines the answer, the host reports it, or the host
cannot give it and the program is told so. This page lists each behavior a program can observe
and the class it has on each host target, so a program that runs on one host is not assumed to
mean the same on another.

- **defined**: the language fixes the answer, and every driver and target gives it. The
  production driver and the simulation driver print the same output for the same program.
- **host-reported**: the host chooses the answer and Wizzy passes it through. The program
  keeps its shape, such as an `Int` of milliseconds or a `Status`, and the value can differ per
  target. The simulation driver answers from its world.
- **unsupported**: the host cannot honor the request. The call returns the typed error
  `Unsupported(what)` rather than a default, a guess or a panic.

The decisions behind the driver are [ADR-0083](../decisions/0083-one-runtime-driver.md) (one
driver, two modes), [ADR-0185](../decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md)
(host waits are completions) and [ADR-0199](../decisions/0199-two-drivers-two-budgets-one-deferred-output.md)
(the platform seam). The formal requests and mappings are `[P-DRIVER]` and `[P-HOST]` in
[core.md](../formal/core.md).

## The matrix

Each row is one fixture in `crates/wizc/tests/fixtures/host/`. `crates/wizc/tests/host_matrix.rs`
reads this table, runs every fixture under both drivers, and checks the cell for the target it
runs on: a `defined` row must print the same text under both drivers, a `host-reported` row must
print the same text apart from its `host:` line and that line must satisfy the row's check, and
an `unsupported` row must print `unsupported:` under both. A fixture without a row, or a row
without a fixture, fails the test.

| Behavior | Fixture | linux | windows | macos |
| --- | --- | --- | --- | --- |
| The wall clock reads milliseconds since the Unix epoch | `clock_wall` | host-reported | host-reported | host-reported (unexecuted) |
| The monotonic clock never goes back and counts a sleep | `clock_monotonic` | defined | defined | defined (unexecuted) |
| File octets round trip exactly | `file_bytes` | defined | defined | defined (unexecuted) |
| A missing file is `NotFound(path)` | `file_missing` | defined | defined | defined (unexecuted) |
| A listing is the immediate names, sorted by `String` order | `dir_listing` | defined | defined | defined (unexecuted) |
| Names that differ only in case are one entry or two | `dir_case` | host-reported | host-reported | host-reported (unexecuted) |
| A listed name that is not valid UTF-8 | `dir_entry_not_utf8` | unsupported | unsupported | defined (unexecuted) |
| A child's exit code is `Exited(code)` | `child_exit` | defined | defined | defined (unexecuted) |
| How a terminated child ended | `child_terminated` | host-reported | host-reported | host-reported (unexecuted) |
| An interrupt ends the program as `exit(130)` after cleanup | `signal_interrupt` | defined | defined | defined (unexecuted) |
| A terminate cancels the root after cleanup | `signal_terminate` | defined | defined | defined (unexecuted) |

The Windows and macOS cells are unexecuted: nothing has run the matrix on those hosts, and each
entry there is a prediction from the host code until someone runs `cargo test -p wizc --test
host_matrix` on that host. A cell marked `unexecuted` has not run on its target: the matrix runs wherever
`cargo test --all-targets` runs, the CI test matrix adds Windows and macOS runners once the
repository is public, and until a cell has run on its target its entry is a prediction from the
host code, not a result.

## Clocks

`time.now_ms()` and `Clock.now_ms` answer the wall clock: milliseconds since the Unix epoch
that the host chooses, and that can jump when the host adjusts it. `time.monotonic_ms()` and
`Clock.monotonic_ms` answer milliseconds since the run began: they never decrease, a completed
`sleep_ms(n)` advances them by at least `n`, and the host's clock adjustments do not move them.
Differences of two readings in one run are meaningful; a reading means nothing across runs.
The driver has two requests, `now` and `monotonic`, so a replay records which clock a program
read.

The simulation driver answers `now` from its world's `nowMs` and `monotonic` from virtual time,
which advances only when a sleep or another timed completion is waited for.

## Paths

The driver takes every path as octets (`HostPath`), not text. A guest can only write a path as a
`String`, so every path a guest sends is UTF-8. A Unix host names a path with any octets and a
Windows host names it with UTF-16, so the production driver passes the octets to a Unix host
unchanged and answers `Unsupported` on Windows for octets that are not UTF-8.

The other direction has the same limit. A directory entry whose octets are not valid Unicode
cannot become a guest `String`, so listing a directory that holds one answers `Unsupported(path)`
for the whole listing instead of dropping the entry or substituting a character. macOS filesystems
refuse such names, so a listing there never meets one.

Two path facts are not in the table because other tests own them. A relative path must not leave
its directory, and on Windows a path naming a device (`CON`, `NUL`, `com1`) is `Denied`
([host_files](../../crates/wizc/tests/host_files.rs)). Whether names differing in case collide is
the `dir_case` row.

## Signals

Signals are the one request the host makes of the program, so they are mapped once:

| Host signal | Driver signal | Program sees |
| --- | --- | --- |
| SIGINT, CTRL_C | `Interrupt` | termination: the root unwinds and runs its cleanup, then the run exits with status 130 as `exit(130)` does |
| SIGTERM, CTRL_BREAK | `Terminate` | cancellation of the root task: the root unwinds and runs its cleanup, and the run reports `task cancelled` and exits with status 1 |
| SIGPIPE | none | ignored: a write to a pipe with no reader returns an error |

`wzi run` installs the handlers. The scheduler asks the driver for a signal once per turn. A
delivered signal is also a wake source of the host wait: on Unix the handler writes a self-pipe that
the blocked `poll(2)` watches with the other descriptors, and on Windows the console handler posts a
packet to the completion port the wait dequeues from. A blocked wait therefore returns at once and
nothing wakes on a timer, so a program parked on a sleep or a pipe still ends. A second interrupt
before the first has been taken ends the process at once with status 130, which is the way out of a
program that never reaches a scheduler turn. Every other console event, such as a close or a logoff,
keeps the host's default. The tree-walking interpreter has no host waits, installs no handlers and
never consults a pending signal.

The simulation world scripts signals in its `signals` field as pairs such as
`[100, "interrupt"]`, a virtual time in milliseconds and a driver signal; a blocked wait advances
virtual time to the first one, so a replay delivers it at the same point.

## Errors

A failed host call maps to a guest error by the host's error kind: `NotFound`, `PermissionDenied`,
`Unsupported` and everything else as `Other`. `Unsupported(what)` names the path or operation the
host could not honor and carries none of the host's message, so its text is the same on every
target. `fs.Error` and `process.Error` both carry it, after their existing variants. A hosting
target with no filesystem or processes, such as a `wasm32` build, answers `Unsupported` for every
filesystem and process request.

## How a terminated child ends

On Unix `process.terminate` sends SIGTERM and the child ends as `Signaled(15)`; on Windows it
calls `TerminateProcess` with exit code 1 and the child ends as `Exited(1)`. A program that
needs to tell a requested stop from a failure compares against the identity it terminated, not
against the status.

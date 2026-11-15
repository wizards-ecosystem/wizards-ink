# ADR-0186: A child process runs with host authority and the launch says so

- Status: accepted
- Date: 2026-11-09
- Amended by: [ADR-0202](0202-four-records-follow-the-m2-audit.md),
  [ADR-0203](0203-eight-corrections-close-the-m2-audit.md)
- Amends: [ADR-0083](0083-one-runtime-driver.md) (`proc.spawn` becomes the top-level effect
  `process`), and [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) (a restricted
  launch that grants `process` warns before `main`)
- Extends: [ADR-0028](0028-stdlib-scope.md) (`std.process` is the module it already names),
  [ADR-0185](0185-a-host-wait-is-a-completion-the-driver-reports.md) (a wait on a child is a host wait),
  [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (`process.Runner` is a
  capability value)

## Problem

Three places say different things about spawning a process.

- [ADR-0083](0083-one-runtime-driver.md) says bare `proc` "means termination only" and that
  "`proc.spawn` remains a distinct full-authority-equivalent effect in manifests and is not granted by
  `--allow proc`". [design/authority.md](../design/authority.md) lines 230 and 249 list `proc.spawn` as
  an escape hatch at the top of the lattice.
- The implementation lists `FULL_AUTHORITY = ["unsafe", "ffi", "proc"]`
  (`crates/wizc/src/authority.rs` line 13) and treats a program whose summary reaches any of them as
  full-authority-equivalent. A program that only calls `exit` carries `proc`, so it is marked as if it
  could run any binary on the machine. [ADR-0128](0128-there-are-two-foreign-boundaries.md) replaced
  `unsafe` and `ffi` with evidence classes, so two of the three entries name effects that no longer
  exist.
- A nested effect name inside `proc` would make `covers` ask two questions about one prefix (does
  `proc` cover `proc.spawn`, and is `proc.spawn` the top?), and a grant spelled `--allow proc` would
  have to mean two things.

Separately, a spawned child is an ordinary OS process. Nothing in the language confines it, so a
launch that grants spawning grants the child's authority along with it. The G-072 threat model names the
shape (C12, a child process inherits host authority) and its rule is to report the inability "before
handing the authority over". The same model asks that a child be named by more than a process id (C13).

## Program

No accepted program spawns a process; the build-plugin and crucible programs of M2 will. The program this
record admits runs a tool with an exact argument vector, reads its output and terminates it by its
identity, not by a bare id:

```wzi no-parse
fn run_formatter(caps: Caps, path: String) -> Result<String, process.Error> uses io, process {
    let runner = process.runner(caps)
    let cmd = process.Command(
        exe: "./bin/fmt",
        argv: ["fmt", "--check", path],
        cwd: ".",
        env: [("LANG", "C")],
        stdin: Null,
        stdout: Piped,
        stderr: Inherit,
    )
    var child = try process.spawn(runner, cmd)
    let id = process.identity(child)
    var out = process.take_stdout(&child).unwrap()
    let text = try process.read(&out, 65536)
    close(out)
    match try process.wait(child) {
        Exited(0) => Ok(text.to_string())
        Exited(code) => Err(process.Error.Failed(code))
        Signaled(_) => Err(process.Error.Failed(-1))
    }
}

fn stop_if_ours(runner: process.Runner, id: process.Identity) uses process {
    match process.liveness(runner, id) {
        Live => process.terminate(runner, id)
        Gone | Mismatched | Unavailable => ()
    }
}
```

## Decision

**Spawning is the top-level effect `process`, declared by `std.process`, and a launch that grants it
says the child is not confined.** `proc` stays termination only, carried by `exit`.
`FULL_AUTHORITY = ["process"]`; the entries `unsafe`, `ffi` and `proc` leave the list, and a program
that only exits is no longer full-authority-equivalent. One `covers` rule keeps one meaning, and
`--allow process` is a whole-effect grant that does not grant `proc` or the reverse. The surface is
`process.Runner` (a `Copy` capability whose bound is an executable path or none, minted by
`process.runner(caps)`), `process.Command(exe, argv, cwd, env, stdin, stdout, stderr)` with each stream
`Inherit | Piped | Null` and `env` a replacement and never a merge,
`process.spawn(runner, cmd) -> Result<Child, Error> uses process`, `process.take_stdout(child: inout
Child) -> Option<Pipe>` (moves once, and the same for stderr and stdin), `process.wait(child) ->
Result<Status, Error>` which parks, `Status = Exited(Int) | Signaled(Int)`, `process.read(p: inout Pipe,
max) -> Result<Bytes, Error>`, `process.write(p, data) -> Result<Int, Error>` returning the accepted count,
and `close(Pipe)`. The argument vector is never re-joined and never passed to a shell. `Child` and `Pipe`
are `opaque resource`s and `Transfer`. `close(Child)` terminates the child with a bounded escalation
(`SIGTERM`, then `SIGKILL` after a driver-fixed grace; Windows has only `TerminateProcess`, which the
documentation states) and reaps it including its descendants: on Linux through a process group and
`PR_SET_PDEATHSIG`, on Windows through a Job Object with kill-on-close. A child is named by
`process.identity(child) -> Identity` (the pid, its start time and a platform token);
`process.liveness(runner, id)` answers `Live | Gone | Mismatched | Unavailable`, and
`process.terminate(runner, id)` never acts on `Mismatched`. A bare pid is never an argument. **Every
surface says the child is unconfined.** In open mode, `process.spawn` records an `exercised` event with
boundary `external-child` and enforcer `Unsupported`, and the manifest keeps the full-authority mark. In
restricted mode, a launch that grants `process` prints `warning[unconfined-child]` before `main` runs
and proceeds, because the grant is the user's choice and the warning is the report of the inability. No
operating-system sandbox is promised in M2; threat C12 stays `assumed`. The scoped grant is
`process:<executable>`, which bounds `process.runner`'s target.

## Rejected

- **`proc.spawn` as a nested effect.** It is the spelling ADR-0083 chose, and it makes `covers` carry
  an exception for one child of one prefix, so `--allow proc` would have to mean "exit" and not
  "spawn". A separate top-level effect has one meaning for `covers` and for the flag.
- **Refuse a `process` grant in restricted mode.** It makes restricted mode useless for the build plugin
  and the formatter that M2 must run, and hides the choice: the user asked for the grant, and the honest
  response is a warning about what it does not confine.
- **Wrap the child in a sandbox (Landlock, seccomp, AppContainer).** Confinement is a platform matrix
  with different guarantees on each OS, and promising one would claim more than M2 can show. It is
  recorded as the later placement for child confinement, and the warning stays until it exists.
- **Address a child by pid.** A pid is reused, so a stored pid can name an unrelated process after the
  child exits, and `terminate` on it would kill the wrong one. Identity with a start time can answer
  `Mismatched`.
- **A shell-string command.** It re-parses arguments and makes injection a property of every caller.

## Interactions

- **Memory:** `Child` and `Pipe` are resources: a normal return, a failing `try`, a panic, a
  cancellation, a resource limit and termination each close them exactly once, and closing a child
  reaps its descendants.
- **Effects:** `process` is a new top-level effect; `proc` is unchanged. `wzi capabilities` lists
  `process` and the full-authority mark, and `uses process` rolls up nothing.
- **Authority:** the child inherits the host's authority. This record states that and does not hide it:
  the warning, the audit event and the manifest mark are one fact shown three times. A plugin allowance
  in the package system maps declared tools to `process`.
- **Concurrency:** `process.wait` and pipe reads are host waits
  ([ADR-0185](0185-a-host-wait-is-a-completion-the-driver-reports.md)); cancellation of a parked wait
  abandons the completion and terminates then reaps the child.
- **Tooling:** `wzi run` prints the warning on stderr before `main`; `--audit`
  ([ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md)) records the event.
- **Native and component boundaries:** a native library or component runs in-process and is not a
  child; `process` covers only an external OS process, and a component is given no `process` import
  unless its binding names one.
- **Self-hosting:** none. Compiler builds do not spawn.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). The one visible change is that a
program calling `exit` is no longer marked full-authority-equivalent, which is a narrowing of the mark
toward what ADR-0083 said. No accepted program spawns. There is no epoch
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

## Acceptance

Task A2 of the M2 plan. `crates/wizc/tests/host_process.rs` covers the exact argument vector, working
directory and replacement environment on Linux and Windows with the test binary re-invoked as the
child, never through a shell; a child's output read in chunks no larger than `max`; cancellation
during a parked read abandoning the completion, closing the pipe, terminating then killing and reaping a
grandchild, and panic, `exit`, a resource limit and normal scope exit each doing the same once; identity
answering `Live`, `Gone`, `Mismatched` and `Unavailable` with a same-pid canary process never
terminated (C13); and `exit` no longer marking a program full-authority.
`crates/wzi/tests/cli.rs` covers `warning[unconfined-child]` before `main` in restricted mode and its
absence in open mode (C12). The research gate is G-072's threat model on the evidence tag, C12 and C13,
and it leaves C12 `assumed`.

## Rationale

The threat model's rule for C12 is to report inability before handing authority over, and a warning at
launch is the cheapest report that cannot be missed. Deno's documentation treats its run permission
(`--allow-run`) as a trust boundary, and the NDSS 2025 study of Deno's permission system ("Welcome to
Jurassic Park") points at coarse permissions and the operating system's ambient authority as where a
permission model stops. Wizzy states the limit in its launch output instead of implying a sandbox.
Separating `process` from `proc` is the smaller change: the lattice already
treats one effect as the top, and the defect was the list that named it. Identity before termination is the
standard guard against pid reuse.

## Revisit if

A confinement mechanism gives the same guarantee on Linux, macOS and Windows for a child, which would
turn the warning into an enforcer and move C12 off `assumed` under a record of its own. Or a plugin
class needs to spawn without a tool name being known at launch, which would reopen the bound on
`process.runner`.

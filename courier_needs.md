# What the courier needs from Wizzy

Handoff from `wizards-ecosystem/wizards-courier` to `wizards-ecosystem/wizards-ink`.
Written 2026-09-05 against wizards-ink `HEAD` of that date. The tree moves fast: verify
every "scheduled in" and "no row yet" claim at current `HEAD` before acting on it.

## What the courier is, in one paragraph

A local-first durable job vendor. One courier per project checkout. A studio declares its
worker processes; the courier spawns and confines them, persists jobs to an append-only
log, orders them, streams transitions and telemetry over a loopback socket, survives
restarts, and reconciles what it finds. Two studios (`wizards-brush`, `wizards-lyre`) and
conclave are its consumers. Its full design is specified and pinned by a conformance
corpus: `wizards-courier/docs/specs/` and `wizards-courier/corpus/`.

**The courier is written in Wizzy or it does not exist.** Its ADR-0001 adopts conclave's
discipline: no implementation in any other language, no shim, no stepping stone. Until
the rows below exist, the courier repository holds only specifications, corpora, mining
evidence and a register. That makes the courier a real, waiting application with a
pass/fail corpus already written: the day Wizzy can spawn, listen and decode JSON, the
corpus turns red or green.

This document asks for nothing bespoke. Every need is a general primitive that conclave
also needs, and the two registers cross-reference each other so wizards-ink sees one
requirement with two consumers.

## The needs

`GATE` blocks the first running courier. `P0` blocks a corpus-green claim on Linux and
Windows. `P1` blocks a studio switching over. The courier's own register is
`wizards-courier/docs/wizzy-handoff.md`; conclave's is
`wizards-conclave/docs/wizzy-handoff.md`.

| Courier | Conclave | Priority | Need | Where wizards-ink schedules it today | Proof the courier will run |
| --- | --- | --- | --- | --- | --- |
| WC-001 | WZ-001 | GATE | Spawn: argv as a vector never re-joined; cwd and environment required; environment replaced, not merged; stdout and stderr bound separately and drainable concurrently; exit as a sum type of normal exit, signal death, failure to start | G-070 (processes as capabilities), G-081 (process lifecycle) | A child started with argv containing spaces and quotes verbatim; environment holds only what was named; both streams drained without blocking; all three exit variants observed |
| WC-002 | WZ-002 | GATE | Children bound to the structured-concurrency scope that started them; terminate then kill; a signal before the kill | G-070; ADR-0130 fault domains; G-092 cancellation atomicity | Cancelling a scope ends its children, including one that never blocks; no orphan after a panic or process termination |
| WC-003 | WZ-003 | GATE | Loopback TCP: listen on `127.0.0.1` with an ephemeral port, learn the port, accept, read and write per connection concurrently, close without leaking | G-070 (network as a capability); no row names a listener explicitly | Two concurrent loopback connections each get a line echoed |
| WC-004 | WZ-005 | GATE | JSON encode and decode, including a streaming line-delimited form; malformed input refused; re-encoding stable | **No roadmap row.** `Json` as a derived trait is specified and unbuilt; nothing names a streaming decoder | `wizards-courier/corpus/wire/` frames decode to expected values and malformed lines are refused |
| WC-005 | WZ-008 | GATE | Atomic file replacement, and an advisory exclusive lock proving single-writer | G-081 (host semantics); G-080 (root confinement regression gates) | A replace interrupted mid-way leaves the old content; a second opener of the root is refused |
| WC-006 | none | GATE | Append a complete line and flush it to stable storage, with the flush's failure reported | **No roadmap row** names durable sync | A flushed line survives a kill immediately after the flush returns |
| WC-007 | none | GATE | A monotonic clock, a UTC wall clock formatted RFC 3339 with milliseconds, and a timeout on a task or channel receive | G-070 (clocks as capabilities), G-081 (monotonic and wall time) | A timeout fires on schedule under the deterministic scheduler; wall-clock output matches the corpus format |
| WC-008 | WZ-014 | GATE | Canonicalization that resolves symlinks, a path's type without following its final component, and a containment predicate on both | G-081 (symlinks), G-080 (symlink confinement) | A write grant through a planted symlink that escapes the root is refused |
| WC-009 | none | GATE | Platform-qualified process identity (pid plus start time), an is-alive check, and kill-by-identity that never kills a reused pid | G-081 (process lifecycle); nothing names identity | A recorded identity whose pid was reused is reported gone, not killed |
| WC-010 | partly WZ-002 | P0 | Kill-on-parent-death for spawned children: Job Object with kill-on-close on Windows, new session plus parent-death signal on Linux | G-070, G-081 | A worker is gone within a second of its courier dying by an uncatchable signal |
| WC-011 | WZ-006 | GATE | HMAC-SHA256 over `Bytes`, constant-time comparison, cryptographically secure random bytes | G-049 (`Bytes`, M1), G-070 (randomness), G-080 (secure versus deterministic randomness), G-081 (stable hashing) | `wizards-courier/corpus/tokens/` vectors verify; tampered ones fail |
| WC-012 | none | P0 | Create a file readable and writable by the owner only, on both platforms, and report when that cannot be guaranteed | **No roadmap row** | Endpoint and secret files are owner-only, or the courier's doctor reports `inconclusive` |
| WC-013 | none | P1 | List a directory; read a file's size and modification time | G-081 | A directory with three declarations loads three |
| WC-014 | WZ-012 | P0 | Incremental read of a child's stdout and stderr as lines while it runs | G-070; no row names incremental reads | A child printing one line a second is observed line by line |
| WC-015 | none | P2 | `Bytes` as a value type | G-049, M1 | Named in G-049's acceptance |
| WC-016 | WZ-010 | P2 | A decision on where OS privilege primitives live: Landlock, AppContainer | The G-072 threat model; ADR-0128's foreign boundaries | An accepted decision, either way |
| WC-017 | WZ-011 | P1 | Running a Wizzy program without the Rust toolchain present | M5 public preview; WZ-011 | `courier` starts on a machine with no `cargo` |

### The four gaps

Four GATE or P0 needs have no roadmap row at today's `HEAD`: **line-delimited JSON**
(WC-004), **durable append and flush** (WC-006), **owner-only file creation** (WC-012),
and **process identity that survives pid reuse** (WC-009). Each is small. Each is also
needed by conclave. If the M2 rows G-070 and G-081 are read as covering them, saying so
in their acceptance text would close the question; otherwise they want rows of their own.

### What the courier does not need

- SQLite or the C-ABI boundary (G-077). The courier persists to an append-only log with
  atomically replaced snapshots, which needs only `std.fs` plus WC-005 and WC-006.
- HTTP (`std.http`). The wire binding is newline-delimited JSON-RPC over a loopback
  socket, chosen because it needs exactly WC-003 and WC-004. An HTTP frontend is later.
- Multicore (M6). One host thread and the deterministic scheduler are enough for a
  courier: every job runs in a child process.
- Actors or `Shared<T>`. Tasks, channels and structured scopes cover the design.

## What the courier offers wizards-ink in return

- **A crucible.** G-110 names four permanent crucibles, one of them "a backend artifact
  store" and one "a package and interop application". The courier is a long-lived
  service with process supervision, a durable log, capability-shaped grants, and a
  corpus of 300-odd cases across six specifications. It presses on G-070, G-081, G-092,
  ADR-0130's failure-domain table, and ADR-0123's authority story with a real program.
- **A first external milestone.** "Wizzy runs lyre's job queue" is a better exit
  criterion than "Wizzy compiles Wizzy" because two consumers and a pass/fail corpus
  already wait for it. Lyre migrates first: its worker is already a separate process
  with a heartbeat lease, so the diff is smallest.
- **Evidence for the capability model.** The worker declaration carries resource grants
  in exactly the vocabulary G-070 attenuates: paths with access modes, network hosts,
  device handles, clocks, environment, processes. The courier reports the enforcement
  level it can provide; when Wizzy can attenuate below the root, the protocol does not
  change.

## What happens on the wizards-ink side, if anything

Nothing is required beyond what M2 already plans. Three things would help:

1. Say in the acceptance text of G-070 and G-081 whether the four gaps above are covered.
2. Register "the courier" beside conclave wherever wizards-ink tracks downstream
   consumers, so a G-row's acceptance can cite `wizards-courier/corpus/` as evidence.
3. When every GATE row closes at one pinned revision, tell the courier repository. Its
   ADR that opens the gate records that pin, and its WC-101 row starts.

## Where to read more

- `wizards-courier/docs/wizzy-handoff.md`: the register, with proofs per row.
- `wizards-courier/docs/specs/`: 001 data model and verbs, 002 worker declaration, 003
  events and telemetry, 004 leases and reconciliation, 005 wire binding, 006 tokens.
- `wizards-courier/docs/mining/`: what brush, lyre and conclave actually do, with line
  numbers; the specifications cite these rows.
- `wizards-conclave/docs/wizzy-handoff.md`: the sibling register; the `WZ-*` rows named
  above are the same requirements seen from the orchestrator.

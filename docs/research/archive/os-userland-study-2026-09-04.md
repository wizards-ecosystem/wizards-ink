# Historical OS-userland study

> **Archived 2026-09-06.** A preserved historical study, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

- First recorded: 2026-08-25, commit `61750123e15b77b83a362f2a011420d43298eede`.
- Last update before archival: 2026-09-02, commit `2a0c1ac9e9273151d20674b4eb3f73fbb00e2899`.
- Moved from `docs/os-userland.md` into research: 2026-09-04.

The original study follows unchanged except for links adjusted to this directory. Its
Wizzy feature schedules, open design forks, and sibling OS observations are historical,
not current implementation facts. The sibling repository was not revalidated for this
archival move. The [current OS-userland guide](../../os-userland.md) maps the accepted
foundation work and its evidence without inheriting this proposal's decisions.

---

# Wizzy as an operating system's userland

**Considerations, not decisions.** Nothing here is normative and nothing here is
committed. It is the list of what would have to be true, built, or decided for
**the Wizard's OS to write its userland in Wizzy**: the shell, the coreutils,
the terminal, and the applications above them. The kernel is not in scope and is
not a candidate: *not a C replacement for kernels* stays an explicit non-goal
([ROADMAP.md](../../../ROADMAP.md)), the kernel stays Rust, and the one crate allowed
to write `unsafe` stays where it is.

References to the OS are to the sibling repository `the-wizards-os`, by path.
Its decisions are cited by their `D-` numbers, which are entries in its
`docs/004-decision-log.md`. The two documents that bind most of what follows are
its `docs/013-application-platform.md` (the ABI charter) and its
`userland/README.md` (what writing a POSIX libc against that ABI found).

---

## 1. Why this is a candidate at all

Three reasons, in descending order of how much they would survive scrutiny.

**The toolchain wall is real and Rust walks around it.** `userland/README.md`
records the measurement: no C compiler on the target machine, LLVM's only
Windows release is MSVC-based and therefore not self-contained, mlibc needs
meson and ninja, and no target triple exists. The OS's own self-contained rule
(D-16) is what makes this a wall rather than a download. A Wizzy runtime is
Rust, and Rust cross-compiles to a bare target with the toolchain that
repository already vendors. **A Wizzy userland does not need the C toolchain
problem solved first.** This is the argument that does not depend on anyone
liking the language.

**The two designs converged independently.** Neither project's decisions were
written with the other in view, and three of the load-bearing ones match:

| Wizzy | The OS |
| --- | --- |
| Authority is possession of an unforgeable value; no ambient authority ([ADR-0009](../../decisions/0009-layered-authority.md)) | A program's power is exactly its handle table; one handle at birth (D-111) |
| Colorless concurrency, green threads, any function may suspend ([ADR-0005](../../decisions/0005-colorless-concurrency.md)) | The ABI must never require one kernel thread per outstanding operation (C-1) |
| `resource` types: linear, non-copyable, closed on every exit path ([ADR-0025](../../decisions/0025-resource-cleanup.md)) | Handles with rights, attenuated on transfer (D-78, D-110) |

**The effect system answers a question the OS has open.** Its ABI charter
reserves an ELF `PT_NOTE` namespace for what a program *requires* and leaves the
placement undecided, image or package, noting that Fuchsia, Android and macOS
all chose the package and all three had one. `wzi capabilities` derives
requirements from proved effects rather than accepting them as a promise. A
*derived* requirement set is a property of the binary, which is an argument for
the image that no hand-written manifest can make. §8 develops this.

---

## 2. The target, stated as constraints

These are properties of the OS, not preferences. Every one is already decided
there, and every one binds anything that runs on it.

| Constraint | Where |
| --- | --- |
| No ambient authority. A program receives exactly **one** handle at birth, its bootstrap channel, and everything else arrives through a channel | D-111 |
| **No filesystem root.** Every name resolves from a directory handle the program was given: `openat` with no `AT_FDCWD` | charter C-3 |
| **No wall clock.** Uptime is monotonic and is all there is | `userland/README.md` |
| No environment variables, and no argv mechanism | implied by D-111 |
| `spawn` only; no `fork` | the OS vision doc |
| W^X: write-plus-execute is refused, so a JIT must map twice | D-12, D-100 |
| Static linking only for now; a dynamic linker needs file-backed mapping with execute, which is not built | `userland/README.md` |
| **Sixteen concurrent programs**, because a program's stack is still the boot-time arena | D-117 |
| 64 handles per process | D-78, D-111 |
| Every operation that can wait has a **ring form**; a synchronous blocking door is refused by rule | charter C-1 |
| Therefore **every blocking entry point is a submission plus a wait**, so a thread inside a synchronous call cannot be interrupted at all | `userland/README.md` |
| Signals are completion entries, dispatched in userspace by the program's own ring loop. No second event plane, no in-kernel signal frame | D-80 |
| **No general cancel.** A *retiring* program's in-flight work is handled; a *running* program withdrawing an operation is unbuilt and named as Phase 7's problem | the charter |
| No uid/gid, umask, controlling tty, hard links, or signal masks, each of which names an ambient authority | `userland/README.md` |
| `dup` maps; `dup2` to a chosen number does not, because the handle table gives no lowest-free promise | D-70 rule 7 |
| Nothing is inherited across spawn, so there is no `CLOEXEC` and nothing to undo | D-111 |
| Randomness is an open ambient-authority question, unanswered until that project's Phase 8 | the charter |

Two of these are worth reading twice. **A libc cannot be the porting story
here**: the cluster above is the same one Plan 9's APE and Fuchsia's POSIX Lite
could not implement, and for the same reason. And **the blocking rule constrains
the whole runtime**, not just I/O: a green-thread scheduler that parks on a host
primitive has nothing to park on.

---

## 3. Language surface

### 3.1 Sized and unsigned integers: the one concrete blocker

`Int` is 64-bit and traps on overflow; there is no unsigned type and no byte
type ([spec/03](../../spec/03-types.md)). Sized and unsigned integers sit in v0.4+ on
the roadmap, scheduled behind an **FFI milestone**, which was the only
motivation in view when that placement was chosen.

A userland program manipulates rights words, handle values, ring indices, ELF
offsets, scancodes and pixels. None of that is expressible today. This is the
change that must move, and moving it touches
[ADR-0013](../../decisions/0013-numeric-semantics.md) rather than adding beside it:
trapping is right for `Int` and wrong for a `u32` that is meant to wrap.

**Open:** whether a byte buffer is `List<U8>` or a distinct type. `List<U8>`
keeps one mechanism; a distinct `Bytes` is what the memory engine would want for
a page-sized read that must not be element-boxed.

### 3.2 No raw pointers ever, and what that forces

Wizzy has no way to name an address and should not acquire one for this. The
consequence is a rule rather than a feature: **the ABI is reached through
builtins and capability values, never through FFI.** All `unsafe` lives in the
Rust runtime; a Wizzy program on the OS sees handles, channels and effects.

That is the same split the OS draws between its `wost` and `kernel` crates, and
it is why `unsafe`, `ffi` and `proc`, the three full-authority effects in
`crates/wizc/src/authority.rs`, should have **no implementation on this
target**. An effect nothing can supply is the strongest sandbox available.

### 3.3 Effect namespaces cost nothing

`effect <path>` declarations mean the compiler hard-codes no effect list, so
`effect wizos.handle`, `wizos.channel` and `wizos.spawn` need no compiler
change. This is the one part of the language that is already ready.

---

## 4. The platform seam

The builtins reach the host directly today.
`crates/wizc/src/interp/builtins.rs` calls `std::fs::read_to_string`,
`std::fs::write`, `std::env::var`, `SystemTime::now`, `std::thread::sleep`,
`std::io::stdin().read_line` and `std::io::Write`. Every one of those is
unavailable, differently shaped, or deliberately absent on the target.

**One trait with two implementations, host and `wizos`, is the whole seam.** It
should be cut before it acquires more callers, and it must not be `#[cfg]`
sprinkled through the builtin table; that is the shortcut AGENTS.md forbids.

| Builtin today | On the OS |
| --- | --- |
| `fs.read_text(path)` | resolve `path` **within a directory capability**; no absolute form exists |
| `fs.write_text(path, s)` | same, and the write right is a separate rights bit (D-78) |
| `env.var(name)` | nothing to implement; values arrive over the bootstrap channel |
| `time.now()` | **monotonic only.** There is no epoch on this machine |
| `time.sleep(ms)` | a ring submission and a wait, not a thread sleep |
| `io.read_line()` | a read on a console **handle** the program was given |
| `io.print(...)` | a write on that handle; there is no stdout |
| `random.*` | no implementation until the OS answers its own question |

### 4.1 Where the seam lives, and the crate split it implies

The VM executes inside `crates/wizc` (`src/vm/exec.rs`, `src/interp/`). The
compiler is a **host tool**; the runtime is a **shipped artifact on the
target**. Those have opposite dependency budgets: one wants Salsa, serde and
`std`; the other wants `no_std` plus `alloc` and nothing else.

Splitting the runtime out of `wizc` is therefore a precondition rather than a
tidy-up, and it is worth doing on its own merits even if this whole document is
declined.

---

## 5. The runtime, off the host

- **`no_std` plus `alloc`.** The allocator sits over the OS's `sys_vm_map`,
  which that project lists as OWED: the kernel has the mechanism and no ring-3
  door yet.
- **The scheduler's park hook is the ring.** Fuel-based preemption already
  counts at call entries and loop back-edges, which is the mechanism a
  never-blocking thread needs. What must become pluggable is what a *blocked*
  green thread does: submit, then wait on the completion queue.
- **Green-thread stacks against a sixteen-slot arena.** Green threads are the
  right shape precisely because the OS caps *programs* at sixteen: concurrency
  inside one program costs no slot. But the guest frame stack is heap-allocated
  data, and the heap is the allocator above.
- **Panics with no host process.** A Wizzy panic prints a trace and exits. On
  the target there is no unwinding, no stderr, and the exit path retires a
  thread with no status anywhere for a parent to read (§7.2). Stack traces need
  symbol data carried in the image, and that machine has no symbolizer.
- **Startup cost and footprint, measured rather than assumed.** A VM plus an RC
  heap per process, on a machine that admits sixteen. This is the number most
  likely to decide the whole question, and nobody has it.

---

## 6. Backend and delivery format

Three routes, not mutually exclusive.

| Route | Cost | What it needs |
| --- | --- | --- |
| **Bytecode, interpreted on target** | lowest, the VM already exists | §4 and §5 only |
| **Wasm, on the OS's own `wasip1` runtime** | medium | the v0.3 Wasm backend, and §6.1 resolved |
| **Cranelift, to native ELF** | highest, best result | v0.4 work, plus an ELF emitter |

The OS makes core Wasm and `wasip1` **first-class app formats** (D-72) and plans
an interpreter-class runtime in its Phase 7. That is a genuine second delivery
path, and it arrives on that roadmap without being asked for.

### 6.1 The collision worth naming

[ADR-0026](../../decisions/0026-interop-components.md) says a Wizzy program **is** a
component. D-72 makes **core Wasm and `wasip1`** first-class and holds the
Component Model as a watch item. Two documents, opposite bets, neither aware of
the other. Whoever writes the first Wizzy program for this OS resolves it by
accident unless it is decided first.

### 6.2 W^X forecloses a JIT quietly

Write-plus-execute is refused (D-12, D-100), so any tiering JIT must map the
same frames twice. Not a blocker for an interpreter or for AOT, and a real
constraint on any future one, named here so a port that trips on it trips for a
stated reason.

---

## 7. Process model and program lifecycle

### 7.1 The bootstrap protocol does not exist in either repository

D-111 gives a child exactly one handle. Everything a program conventionally
starts with, meaning arguments, environment, console, working directory, and the
capabilities its effects prove it needs, has to arrive as a negotiated message
over that channel, and **no such protocol is written anywhere**.

This is the largest single missing piece, and it is a *userland* ABI: frozen by
its first caller, exactly the way the handle table and the ring were. Fuchsia's
`processargs` and WASI's preopens are the shapes to argue against. It is also
where `main(caps: Caps)` would get its `Caps` (§8).

### 7.2 Exit status has nowhere to live

The OS's `exit` retires a thread. Nothing carries a status to a parent, and
nothing notifies a parent at all; peer-close on the bootstrap channel is the
cheap answer and may be the right one, but it is undecided. A shell needs both.

### 7.3 Spawn takes a file, not a name

That kernel loads *the* initrd program today. A Wizzy program that spawns
another resolves a name in a directory capability and passes the resulting
handle. That is also the OS's second caller for its `libs/elf64`, whose
duplicate transcription in `xtask` is a debt it has carried since D-105.

### 7.4 There is no installer

[ADR-0034](../../decisions/0034-effect-versioning.md)'s install-time approval diff,
the best part of the authority design, has no install step to attach to on a
machine with no package system and no network until that project's Phase 8. It
is not lost; it is simply later than everything else here.

---

## 8. Authority: the join, and the fork it would close

The layered model ([design/authority.md](../../design/authority.md)) maps onto the OS
almost line for line:

| Layer | Wizzy | The OS |
| --- | --- | --- |
| 1. effects | proved by the compiler | none |
| 2. capability values | root `Caps` injected into `main`, attenuated by ordinary methods | the bootstrap channel and what it hands over; rights attenuate on transfer (D-110) |
| 3. launch flags | `--allow io --allow fs.read` shrinks the root before `main` | what the **spawner** chose to grant |
| 4. manifests | derived from effects, never written | the reserved `PT_NOTE` namespace |

**Layer 3 stops being a development convenience.** On a host, `--deny-all` is a
flag someone remembered to pass. Here, a capability the spawner did not send
does not exist in the child's world at all.

**The `ambient` effect cannot be implemented on this target, and that is the
interesting part.** [ADR-0009](../../decisions/0009-layered-authority.md) models the
friendly free functions (`fs.read_text(path)`) as sugar over an implicit
capability carried by a deniable `ambient` effect. There is no ambient authority
here to carry it. So this OS is the **first target where cap-strict is not a
mode but the only thing that compiles**: a strong test of the design, and a
hard constraint on the standard library (§9).

**And layer 4 closes the OS's open fork.** That project could not choose between
declaring requirements in the image and declaring them in a package, and the
reason was that a package manifest is *promised*. A manifest derived from proved
effects is not promised; it is a fact about the binary, and it cannot be
separated from it. That is the argument for the image, and it is available to
this pairing and to no other.

---

## 9. Standard library

[ADR-0028](../../decisions/0028-stdlib-scope.md)'s outer ring, with each minting
capability shipping alongside its simulated twin, is already the right shape, and
the simulated twin is what would let a Wizzy program be *tested on the host* and
*run on the target*. That matters more here than usual: the OS verifies hardware
behaviour by booting, and a boot per test is expensive.

What has to change in the surface:

- **`fs` becomes capability-first.** Not "also supports directory handles";
  there is no other form. The free functions have no implementation there.
- **`time` splits.** Monotonic and wall are different capabilities on a machine
  that has one and not the other, which is what WASI settled on.
- **`io` is a handle**, not a stream that exists by default.
- **`env` is absent.** Its values move to §7.1.
- **`random` is absent** until the OS answers its own question about it.

---

## 10. Concurrency, and one name used twice

The alignment is the best thing in this document (§1), and it has two edges.

**Cancellation.** Trio semantics, where the first child failure cancels its siblings,
level-triggered so it reaches a thread that never blocks
([ADR-0031](../../decisions/0031-liveness.md)), requires withdrawing operations
already submitted. The OS has no general cancel and says so, calling it Phase
7's problem and declining to add "an opcode with no caller." **Wizzy is that
caller**, and this is the clearest case of one project's decision scheduling the
other's work.

**`Channel<T>` and the OS's channel are two different things.** Wizzy's is
in-process between green threads, typed, with rendezvous and buffered sends. The
OS's is between *programs*, carries bytes and handles, and attenuates rights at
both ends (D-110). Giving them one name would be the "two constructs secretly
one" rule applied backwards: this is one name secretly covering two things.
Endpoint linearity ([ADR-0031](../../decisions/0031-liveness.md)) is what unifies them
at the *type* level: an OS channel endpoint is a `resource`, closed on every
exit path, which is exactly a handle.

---

## 11. Build, gate and tooling

- **The first artifact command now exists.** When this audit was written there was no
  `wzi build`. ADR-0114 subsequently added `wzi build [file] --output <path>` for the
  closed portable-bytecode subset and a compiler-independent runtime. A target-selecting
  `wzi build --target wizos`, the full-language runtime split, and the OS adapter remain
  future work.
- **Two gates, one artifact.** The OS's gate is its `xtask ci`, and its phases
  close on a VMware boot; Wizzy's is `cargo test` plus the corpus. Which one
  owns a Wizzy program that must boot is undecided, and the honest answer is
  probably the OS's, with the host-simulated twin (§9) carrying the fast half.
- **Reproducibility already holds on one side.** That project's disk image is
  byte-reproducible today; a Wizzy artifact inside it must not be what breaks
  that.
- **Debugging is a serial line.** No debugger, no symbolizer on that machine.
  Whatever a Wizzy panic prints is the entire diagnostic.
- **Its D-28 applies to anything shipped there**: every check is broken once and
  watched to go red, and every check gets a mutation. That is a real cost per
  Wizzy-side check that lands in the OS gate, and a discipline worth importing
  rather than resenting.

---

## 12. Sequencing, if it were pursued

In cost order. Each step is useful on its own even if the next never happens.

1. **Cut the platform seam** (§4) and split the runtime out of `wizc` (§4.1).
   Useful for Wasm, for embedding and for testing, independent of any OS.
2. **Decide the integer question** (§3.1) and move it off the FFI milestone.
3. **Write the bootstrap protocol** (§7.1), in the OS repository, not this one.
   It is that project's ABI and it blocks its own shell first.
4. **Resolve the component / core-Wasm fork** (§6.1) before either side acts.
5. **Make `time` and `fs` capability-first** (§9), correct on every target, not
   only this one.
6. Only then: a Wizzy program that runs on the OS, over whichever of §6's three
   routes is cheapest at the time.

**What must not be started early:** the native backend, the package system, and
anything that competes with closing the memory engine. Self-hosting is gated on
the memory model being stable through one full version, and this work does not
change that gate: it adds a second consumer to a language whose memory
behaviour is still being decided.

---

## 13. What would say this is a bad idea

Written down so the answer is falsifiable rather than enthusiastic.

- **Footprint.** If a VM plus RC heap per process cannot fit sixteen programs on
  the target, the interpreted route dies and everything waits on Cranelift.
  Unmeasured today, and the cheapest thing here to measure.
- **Numeric destabilisation.** If sized and unsigned integers cannot be added
  without reopening [ADR-0013](../../decisions/0013-numeric-semantics.md), the cost is
  paid in the language's core rather than at its edge.
- **A moving ABI.** The OS is at Phase 6 of thirteen. Its handle table and ring
  are settled; its bootstrap protocol, cancellation, exit status and filesystem
  are not. Writing a runtime against an ABI in motion is how a runtime gets
  rewritten.
- **Attention.** Some of Wizzy's own exit gates are unfinished: effect-aware semver and
  the generated corpus harness. The memory benchmark comparison has since been held
  ([results](../../../benchmarks/memory/RESULTS.md)). A second consumer is a good forcing
  function only when the first one is done.
- **The one-mechanism rule.** If the OS seam ends up as a second standard
  library rather than a second implementation of the first, the design has been
  violated rather than extended, and §9 is where that would show first.

---

## 14. Non-goals, restated

- **The kernel is not in scope.** It stays Rust, and the non-goal in
  [ROADMAP.md](../../../ROADMAP.md) stands unamended. What is considered here is
  userland, which is a different claim, stated explicitly so the existing
  non-goal is not read as having already settled this question.
- **No FFI is required, and none should be added for this.** §3.2.
- **This document decides nothing.** Every fork it names needs an ADR before any code:
  the integer schedule, the component bet, the channel naming, the seam's owner, and the
  manifest placement. Several of them belong in the OS's decision log rather than in
  [docs/decisions/](../../decisions/).

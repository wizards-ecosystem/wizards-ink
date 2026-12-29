# ADR-0030: A Capability Ships With Its Simulator

- Status: accepted; runtime boundary, trace ownership, and scheduler strategy seam
  completed by [ADR-0083](0083-one-runtime-driver.md)
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (the 2026-09-06 amendment's `scope deterministic` clause goes. The compile-time part of this design is what the effect system still does: a function that reaches time or randomness must declare it in `uses`, and the summary keeps the facet. That is not a compile-time guarantee that a run is schedule independent. Simulation, replay and the capability rule stand)
- Amended by: [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) (the twin rule
  names `secrets`)
- Date: 2026-08-24
- Extends: [ADR-0028](0028-stdlib-scope.md), [ADR-0008](0008-effects-dial-3.md)

## Problem

A concurrent bug that appears one run in ten thousand is reproduced by luck. Under
deterministic simulation testing it is reproduced by a seed: the program runs against a
simulated clock, network, filesystem and entropy, driven by a scheduler the test owns,
so a run is a pure function of its seed. Save the seed, replay forever, then fuzz the
seed space.

The demand is not speculative. FoundationDB built a language (Flow) to get this;
Antithesis built a deterministic hypervisor because no runtime owns scheduling, time and
entropy together; Go shipped the time-only slice as `testing/synctest` in 1.25. No
language makes whole-program DST a compiler-checked guarantee, and no mechanized theorem
links any simulator's schedule space to real executions (`cited` — a 2026-08 survey of
the field, and a statement about what other people have published rather than about
Wizzy).

Wizzy already owns the three things everyone else works around: scheduling (fuel
preemption, deterministic by design), the effect system, and value semantics. And it has
the property the cautionary tale turns on — **a function that touches time cannot
type-check as pure**, so undeclared nondeterminism is a compile error. Pony shipped a
deterministic test mode *without* a static guarantee and it silently rotted for four
years while scheduler paths read real clocks.

What was undecided is whether any of that is a commitment.

## Decision

**A capability does not enter the minting core without a simulated twin.** Four parts.

**1. Determinism is a spec requirement of the whole standard library.** Not of the core
— of everything ([ADR-0028](0028-stdlib-scope.md) made the library large, which makes
this bind more, not less):

- Hashing is seeded per process; iteration order never depends on a hash value.
  Insertion-ordered maps are already decided ([spec/03](../spec/03-types.md)).
- No address, pointer value, or allocation identity is observable. Nothing derives an
  ordering from one.
- Float operations are IEEE-754 with no fast-math, no FMA contraction, and no
  reassociation; the same expression on the same inputs gives the same bits on every
  backend.
- A library function that would violate any of these does not ship.

**2. One scheduler, two drivers.** The runtime keeps a single scheduler and gains a
driver seam: the production driver is fuel preemption as built; the test driver takes a
**strategy as an ordinary capability value**. PCT/PCTCP is the default strategy — it
carries a probabilistic bug-finding bound — and DPOR is opt-in for state spaces small
enough to exhaust. The seam is decided now because retrofitting a second driver after
concurrent code exists is the expensive kind of change; the strategies themselves can
land one at a time.

**3. Every minting capability has a simulated twin, and the twin is the gate.**
`std.net` does not ship without `std.net.sim`; the same for `fs`, `time`, `random` and
`process`. Fault injection is behaviour of the simulated capability, not a separate
framework — a simulated filesystem that returns `Err` on the 37th write is an ordinary
value the test constructs. **The claim this buys:** a program that type-checks against
only simulated capabilities runs bit-reproducibly from a seed, and the compiler is what
enforces "only" — an unsimulated capability cannot be reached, because it was never
handed in.

**4. A recording is an effect trace, not a seed.** Seeds stop reproducing the moment the
code changes, which is precisely when a bug report is being worked on. The recorded
artifact is `(seed, fuel schedule, effect log)`, and the effect log is the load-bearing
part: it replays against changed code as far as the effects still line up, and says
where it diverged when they stop. This is decided now because it fixes the effect-log
format, which everything else reads.

**5. The adequacy theorem joins the Lean track, with no date.** Soundness of schedule
exploration with respect to Mazurkiewicz-trace abstraction, calibrated by the empirical
finding that exhaustive exploration rarely completes and guided sampling wins. It sits
beside the DRF and totality theorems ([ADR-0029](0029-marked-core.md)), not in front of
a milestone.

## The honest scope

- **Schedules, never faults.** The theorem covers exploration of the schedule space. It
  says nothing about whether the simulated world models the *right* failures. Jepsen
  found seven crashes in the most celebrated DST system because its simulator did not
  model the right faults, and that failure mode is not removable by a theorem.
- **Foreign code is inside.** A component ([ADR-0026](0026-interop-components.md)) is
  instantiated with the capabilities it is handed, so handing it simulated ones puts it
  inside the simulation rather than outside the claim. That is the single largest reason
  the boundary is a capability boundary.
- **Timing is not simulated.** A simulated clock makes time reproducible, not realistic.

## Consequences

- The simulator requirement is a real tax on the standard library, and it is the tax
  that keeps the guarantee from rotting. It is also why `std.net` is a bigger commitment
  than it looks.
- Schedule strategies being capability values means a test *declares* its scheduling
  authority the way it declares everything else, and a test that forgot to take one
  cannot silently fall back to production scheduling.
- The two-driver seam is the second consumer of the scheduler, which is what will
  surface any place production scheduling is entangled with the runtime rather than
  separable from it.
- Harness-level facilities — white-box protocol invariants, hash-chained state checking,
  coverage measured over abstract states derived from effect signatures — are ordinary
  ring libraries over this base, not part of it.

## Bounded exploration

Amended 2026-12-29 under ADR-0256. PCT applies to the finite choice horizon estimated
by the FIFO run, then FIFO continues execution. Ordinary seeded simulation uses
10,001 priority choices before FIFO continuation. The probabilistic exploration
bound applies to the PCT prefix. It does not claim coverage of arbitrary executions
after that prefix. This keeps a runnable canceller from being starved forever by a
yielding task. Recorded decisions include the FIFO continuation and replay exactly.

## Revisit if

The simulator requirement blocks a capability that is clearly worth having and genuinely
cannot be simulated faithfully. That is evidence the gate is drawn in the wrong place,
and the answer is a superseding ADR naming the capability — not an exception.

**Amended 2026-09-06.** [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) adds
`secrets` to decision 3's list: `std.secrets` ships with a seeded twin drawn from a stream
independent of the replayable one and of the scheduler, `scope deterministic` forbids it as
it forbids `random`, and a recording that holds a secret reply is itself treated as a
secret.

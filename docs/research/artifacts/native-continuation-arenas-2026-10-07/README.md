# Native continuation arena measurements, 2026-10-07

These untimed measurements test dead-field reclamation and backend agreement for
resident native continuations. [measurements.json](measurements.json) retains the
source identities, observations, transition counters, guest counters and isolated
negative control behind the [native cost record](../../native-cost-2026-09-27.md#resident-arena-reclamation-2026-10-07).

The probe ran the seven committed memory workloads and three memory fixtures on the VM,
native execution and counted native execution at the fixed base and implementation.
All observations agree across backends and revisions; the nine existing transition
counters and counted guest counters are unchanged. The two reclamation fixtures each
clear 6,176 fields over sixteen resets. Allocation churn clears 494,109 fields in one
reset. The live-tree fixture and the other six workloads report no resets.

The base was built from a fresh archive of the named base commit. The candidate's
runtime inputs are checked against the implementation commit; its source snapshot,
linked library hashes and nonverbose build log are retained. That log names the main
source checkout but does not map a compiler-artifact record to the linked library hash.
The packet discloses this limit and the later strengthening of one test-only module,
which is excluded from the measured runtime inputs.

The negative control independently passes the selected test in an unchanged fresh
archive with its own build directory. Removing only the resume-point reclamation call
rebuilds the library and test executable, then fails at the test's reset-count assertion.
Cargo's artifact records bind both builds to the archived sources. Both executions,
their artifact hashes and the mutation are retained in the JSON packet.

These results are `tested` evidence for the named programs. Arena clearing retains the
buffer's capacity for reuse; reclaimed field counts do not measure bytes returned to the
operating system. Counted execution disables the compact tree representation, so its
guest counters establish cleanup agreement rather than arena reclamation. The base has
neither reclamation counter: its two zero placeholders are explicitly unavailable,
not measured zeros. This packet adds no timing gate, nightly qualification or milestone
declaration.

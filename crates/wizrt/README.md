# wizrt

`wizrt` validates and executes versioned Wizzy bytecode. It uses `core` and `alloc`, has
no compiler or host-I/O dependency, and reaches a platform only through its `Platform`
trait.

Validation and execution are bounded. Hosts may select instruction, frame, live-register,
and cumulative-output limits through `ExecutionLimits`; the default profile is documented
in `docs/design/portable-bytecode.md`.

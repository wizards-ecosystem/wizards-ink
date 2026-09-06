# wizrt

`wizrt` validates and executes versioned Wizzy bytecode. It uses `core` and `alloc`, has
no compiler or host-I/O dependency, and reaches a platform only through its `Platform`
trait.

Validation and execution are bounded. Hosts may select instruction, frame, live-register,
and cumulative-output limits through `ExecutionLimits`; the default profile is documented
in `docs/design/portable-bytecode.md`.

The frame allowance counts the entry and simultaneous guest calls, with a default of
65,536. Refusal returns `ExecutionError::ResourceLimit` with the `guest-call-depth`
budget, configured `usize` limit, attempted depth and refused body. Its optional call
site names the caller body and instruction PC; `None` identifies host entry. Other
resource limits retain their distinct traps. This host outcome does not change the
bytecode format.

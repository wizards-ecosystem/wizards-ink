# wizrt

`wizrt` validates and executes versioned Wizzy bytecode. It uses `core` and `alloc`, has
no compiler or host-I/O dependency, and reaches a platform only through its `TargetDriver`
trait.

Hosts select instruction, frame, live-register, and cumulative-output limits through
`ExecutionLimits`. The
[portable-bytecode contract](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/portable-bytecode.md)
owns the format, supported subset, validation rules, and default limits. This is a
detached scalar runtime, not an implementation of the whole language.

The frame allowance counts the entry and simultaneous guest calls, with a default of
65,536. Refusal returns `ExecutionError::ResourceLimit` with the `guest-call-depth`
budget, configured `usize` limit, attempted depth and refused body. Its optional call
site names the caller body and instruction PC; `None` identifies host entry. Other
resource limits retain their distinct traps. This host outcome does not change the
bytecode format.

See [STATUS.md](https://github.com/wizards-ecosystem/wizards-ink/blob/main/STATUS.md) for
implementation and release limits.

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.

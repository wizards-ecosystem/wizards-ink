# wizwasm

`wizwasm` compiles a validated scalar [Wizzy program](../wizrt/) into a core
WebAssembly module. It emits code for each basic block. Calls place their
arguments and return records in the module's one fixed memory, so recursion
uses the program's frame and register budgets independently of the engine's
call stack.

The default exports are `memory` and `main() -> i32`. A program imports only
the console writers it calls from `wizzy.target`. Each takes an i32 offset and
an i32 byte length into memory and returns zero for success. `stdout` receives
the terminating newline from `print`. `stderr` receives the exact string
passed to `eprint`. There are no WASI imports.

A host can pass the caller's memory, offset and length to
[`wizrt::WasmConsole::write`](../wizrt/src/driver.rs). It checks the unsigned
byte range and UTF-8 before borrowing the text for one `TargetDriver` call.
Return a nonzero status for an invalid slice or a refused write.

`main` returns the numeric value of [`Exit`](src/lib.rs). On `Exit::Panic`,
the first two little-endian u32 words in memory give the offset and length of
the panic message. A new call resets the budgets and clears the message.
A host must leave memory intact between calls. Reentry from a writer fails
with `Exit::Reentrant`.

`emit` accepts the host's import and export names as data. A host can supply
different names while keeping the same calling convention. The default names
belong to Wizzy. An OS integration must verify its own mapping and behavior.

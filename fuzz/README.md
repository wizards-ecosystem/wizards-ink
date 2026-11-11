# Fuzzing Wizzy

The permanent fuzz matrix runs on Linux with `cargo-afl` 0.18.2. Each target reads one
input from standard input and exits after one bounded operation, so AFL executes every
case in a fresh forkserver child.

| Target | Invariant |
| --- | --- |
| `lexer` | Token spans are contiguous, ordered UTF-8 boundaries that reconstruct the source |
| `parser` | The recovered tree reconstructs the token stream and keeps every node and child in bounds |
| `formatter_idempotence` | Formatting successful input twice produces the same bytes |
| `checker_rollback` | Dropping a prepared candidate preserves the published session; committing the same edit agrees with a fresh session |
| `bytecode_validator` | Every accepted image validates, re-encodes canonically, and decodes to the same image |
| `backend_differential` | The tree-walking and bytecode backends agree on stdout and panic text for generated, well-typed, terminating programs |
| `compiler_budgets` | Every compiler phase returns the same typed outcome, detail, and construction, retirement, answer, and publication accounting under the same boundary profile |
| `binding_contract` | Arbitrary `binding` and `component` declaration text never panics the contract validation, and every refusal is a named diagnostic whose `unsupported-boundary` carries one of the seven closed reasons; a clean binding reads whole, every function of it fits the shape table, and arbitrary argument values are accepted or refused by `prepare` without reaching a library |
| `component_imports` | An arbitrary set of imports and exports on a component either instantiates with exactly the declared imports and exports or is refused with `component-import-denied`, `component-world-mismatch` or `unsupported-boundary` naming the import |
| `package_file_parser` | Parsing a package file, lockfile, or registry index is bounded, and what parses emits text that parses to the same document |
| `package_resolver` | Version selection is the greatest minimum over every version reached, including through requirement loops, the same under every ordering of requirements, satisfies each requirement, is charged to the request, and yields a lock that holds up offline and parses back to itself |

The compiler-budget target keeps each phase result alive through observation and then
retires it through its canonical request boundary. Lex, parse, and lower retire their
prepaid `Arc` handles; analysis retires its admitted `ModuleData`; checking retires the
complete module collection and `Checked` graph; and formatting retires either returned
text or diagnostics. The harness keeps its one prepared, metered answer alive through
`try_publish` and drops it afterward. The target performs no separate diagnostic
allocation for analysis and no unmetered outcome formatting.

## Tracked seed corpora

The checked corpus contains 64 seeds and 17,290 bytes. The selection considered the
1,284 `.wzi` files under `examples/`, `crates/wizc/tests/fixtures/`, and `fuzz/fixtures/`,
then kept one compact seed for each materially different accepted, recovery, rollback,
budget, backend, or bytecode shape.

| Target | Input encoding | Seeds | Bytes |
| --- | --- | ---: | ---: |
| `lexer` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB | 7 | 2,251 |
| `parser` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB | 7 | 2,841 |
| `formatter_idempotence` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB | 7 | 1,188 |
| `checker_rollback` | Little-endian `u16` work limit in bytes 0 and 1; lossy UTF-8 source follows, limited to 16 KiB; bit 0 requests cancellation | 7 | 2,062 |
| `bytecode_validator` | One canonical portable bytecode v1 image, limited to 1 MiB | 4 | 3,164 |
| `backend_differential` | A nonempty cyclic byte-choice stream, limited to 4,096 bytes | 7 | 7 |
| `compiler_budgets` | Nine bytes select the profile fields modulo six; lossy UTF-8 source follows, limited to 8 KiB | 7 | 2,330 |
| `binding_contract` | Bytes from offset zero, decoded with lossy UTF-8, limited to 16 KiB | 4 | 1,439 |
| `component_imports` | Three bytes pick the denied imports a component carries, whether it imports and exports the declared `log` and `run`, and whether the declaration lists `log` | 4 | 12 |
| `package_file_parser` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB | 6 | 1,759 |
| `package_resolver` | A nonempty cyclic byte-choice stream that picks the versions, requirements and roots of five packages | 4 | 237 |

[`corpus/inventory.json`](corpus/inventory.json) binds every seed to its exact encoding,
source fixture or generator, semantic coverage shape, and SHA-256 digest. For each target,
the runner rejects a missing or extra file, a digest or encoding mismatch, duplicate bytes
or shapes, and fewer than three distinct shapes. After this validation it stages and
replays every corpus and regression input twice through the matching target before AFL
starts. Fuzz-workspace tests also decode and canonically re-encode every bytecode seed and
check the exact backend selector, rollback header, and compiler-profile choices.

These seeds were derived from existing fixtures, accepted examples, or the target harness
named by the inventory. The tracked corpus is not the output of `cargo afl cmin`. The
wrapper runs `cmin` for every target and retains its output for review. That output is a
subset AFL selects to keep the corpus's coverage, so it can drop a seed that still
carries a distinct semantic shape. `cargo afl tmin` reduces an individual retained
crash, hang, or invariant failure; it does not minimize an ordinary corpus seed.

On 2026-09-13, at commit `b12c8fe`, the one-second local qualification and a 300-second
campaign both passed for all seven targets under Python 3.13.7. Every target ran `cmin`,
which kept every tracked seed, and fuzzed with zero saved crashes and hangs. The
[fuzzing-matrix record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/fuzzing-matrix-2026-09-10.md#retained-2026-09-13-qualification-and-campaign)
holds the retained reports and what they establish. G-025 was declared held on
2026-09-22 at `d44141f`, on the seven CI-equivalent per-target jobs of 2026-09-17 and that
qualification ([declaration](../docs/declarations/m1.md)); no
hosted runner has executed the matrix, which the declaration records as a limitation.

The source targets accept `&str`, so their raw bytes are deliberately normalized with
`String::from_utf8_lossy`. Invalid UTF-8 file handling remains at the project reader
boundary. The unit fixture
`cancelled_input_is_not_read_and_invalid_utf8_keeps_the_load_error` and the CLI fixture
`formatting_refuses_source_size_before_reading_invalid_bytes_beyond_the_limit` cover the
encoding error and its precedence against the source-byte limit. Pulling filesystem input
loading into a lexer, parser, formatter, rollback, or phase-budget target would mix a
different boundary into that target's invariant. The fixed target matrix therefore
keeps this exact fixture coverage.

Install the pinned driver and run one target through the evidence-producing wrapper:

```sh
cd /path/to/wizards-ink
mkdir -p target
CARGO_HOME="$(mktemp -d "$PWD/target/fuzz-cargo-home.XXXXXX")"
export CARGO_HOME
export PATH="$CARGO_HOME/bin:$PATH"
cargo install --locked --version 0.18.2 cargo-afl
cargo fetch --manifest-path fuzz/Cargo.toml --locked
python3 scripts/fuzz_matrix.py --target lexer --seconds-per-target 300
```

A successful run exits with status zero and writes a passing
`target/fuzz-matrix/execution.json`.

Omit `--target` to run every target. Reports, logs, staged inputs, AFL queues and
findings are written under `target/fuzz-matrix/`. The runner refuses output outside the
repository's `target/` directory, replays every tracked corpus and regression input twice,
and never changes a tracked seed. AFL receives those combined inputs. Before fuzzing,
`cargo afl cmin` runs on a separate content-addressed copy of the tracked corpus with no
regression reproducers, under the same controlled environment and process-group
ownership. Its deadline is `--cmin-timeout-seconds` (600 by default). A target fails
before fuzzing when `cmin` exits nonzero, times out, changes its staged input, or writes
anything but a nonempty subset of that input to `minimized-corpus/`. The runner builds
offline after the explicit fetch, strips ambient
compiler and AFL controls, and rejects Cargo configuration from its cache home or any
checkout ancestor outside the source-bound repository. Repository-local `.cargo` files are
hashed with the source; the complete Cargo configuration policy is recorded before and
after the run. The runner requires AFL's crash and hang counters to be zero
and to agree with both retained finding directories. The numeric `run_time` in each
target's `fuzzer_stats` must be at least `--seconds-per-target`; a zero exit before that
duration fails qualification. On Linux, the runner records `/proc/sys/kernel/core_pattern`
and refuses a userspace crash-handler pipe because that configuration cannot support
trustworthy AFL crash classification. After a command's leader exits, the wrapper waits a
fixed 0.25 seconds for the rest of its process group to exit on its own, then terminates
any remaining member and fails the command. Each command's `process_group_drain` record
shows whether members remained and how long they took to drain. Process output has a
bounded drain period after cleanup, so a descendant that escapes the owned process group
cannot keep the wrapper waiting on an open pipe. After any successfully spawned AFL run, the wrapper inventories
its output before finalizing the command result, so a nonzero exit or timeout cannot hide
a retained finding or its `tmin` command.

The report stores each executed replay's arguments, working directory, standard-input
path, and complete controlled environment under `replay_records`. The executed `cmin`
command, its exit status and log, and the input and output file counts and SHA-256
digests are under `corpus_minimization`. An unrun `cargo afl tmin` command appears only
for each finding AFL retained. Both commands preserve the fuzz run's no-memory limit and
30-second execution timeout; a hang command also selects AFL's hang mode. Compare each
target's `minimized-corpus/` with the shapes in the inventory. Remove a tracked seed only
when it adds no distinct shape, and update the inventory in the same change.
When a run finds a crash, hang, or invariant failure, first reproduce it from the retained
evidence path, run its recorded `tmin` command, inspect the result, then add one stable
reproducer to `fuzz/regressions/<target>/`. Run the wrapper again to prove the reproducer
is deterministic before submitting the change. Keep a separate fixture only when it
represents a distinct root cause or invariant.

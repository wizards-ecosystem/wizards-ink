# Fuzzing Wizzy

The permanent fuzz matrix runs on Linux with `cargo-afl` 0.18.2. Each target reads one
input from standard input and exits after one bounded operation, so AFL executes every
case in a fresh forkserver child.

| Target | Invariant |
| --- | --- |
| `lexer` | Token spans are contiguous, ordered UTF-8 boundaries that reconstruct the source |
| `parser` | The recovered tree reconstructs the token stream and keeps every node and child in bounds |
| `formatter_idempotence` | Formatting successful input twice produces the same bytes |
| `backend_differential` | The tree-walking and bytecode backends agree on stdout and panic text for generated, well-typed, terminating programs |
| `package_file_parser` | Parsing a package file, lockfile, or registry index is bounded, and what parses emits text that parses to the same document |
| `package_resolver` | Version selection is the greatest minimum over every version reached, including through requirement loops, the same under every ordering of requirements, satisfies each requirement, is charged to the request, and yields a lock that holds up offline and parses back to itself |
| `wirm_image` | Decoding a WIR-M image never panics and allocates in proportion to its input, and an image that decodes and verifies re-encodes to its own bytes |
| `checker` | Checking a program that parses cleanly never panics, finds the same diagnostics twice, and under a work budget the first byte picks either finds them within it or stops at it |
| `portable_artifact` | A portable artifact that decodes re-encodes to its own bytes, and running any input ends within its step, frame, register and output bounds without a panic |
| `engine_parties` | A generated program with tasks, channels, resources, errors and supervision, probed after every statement, gives the same output and exit on the VM, native code, unoptimized native code and, where it covers the program, the reference oracle |

## Tracked seed corpora

The checked corpus contains 77 seeds and 554,112 bytes. The selection considered the
`.wzi` files under `examples/` and `crates/wizc/tests/`,
then kept one compact seed for each materially different accepted, recovery, backend,
or package shape. The four image seeds are the WIR-M images of `examples/v0.1/hello.wzi`,
`structs.wzi`, `enums.wzi` and `collections.wzi`; the twelve others are the malformed images
of `vm::verify::tests::a_malformed_image_is_refused_or_traps`, each named for its change, which
the verifier refuses or the VM traps on. `cargo run -p wizc --example image_seeds` writes all
sixteen from the current toolchain; run it whenever the image format, the built-in types or the
compiler's output for those programs changes. The two portable-artifact seeds are what
`wzi build --emit image` makes of `examples/v0.1/hello.wzi` and of the scalar-contract artifact fixture, the only corpus programs
inside the portable subset. The eight checker seeds are six refusal programs, two for linearity and one each for effects,
task scope, capabilities and exclusivity, and the accepted `examples/v0.2/traits.wzi` and `effects.wzi`.

| Target | Input encoding | Seeds | Bytes |
| --- | --- | ---: | ---: |
| `lexer` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB | 7 | 2,251 |
| `parser` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB | 12 | 7,040 |
| `formatter_idempotence` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB | 7 | 1,188 |
| `backend_differential` | The generator's choices, one byte a draw and 0 once the input ends, limited to 4,096 bytes | 8 | 16 |
| `package_file_parser` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB | 6 | 1,747 |
| `package_resolver` | A nonempty cyclic byte-choice stream that picks the versions, requirements and roots of five packages | 4 | 237 |
| `wirm_image` | The bytes of one image, limited to 1 MiB | 16 | 540,398 |
| `checker` | Bytes from offset zero, decoded with lossy UTF-8, limited to 64 KiB; the first byte also picks the work budget | 8 | 5,818 |
| `portable_artifact` | The bytes of one portable artifact, limited to 1 MiB | 2 | 491 |
| `engine_parties` | The rich generator's choices, read the same way, limited to 4,096 bytes | 7 | 14 |

Each target's invariant is a function in `src/lib.rs`, and the binary only feeds it standard input.
The crate's seed test replays every corpus and regression input of every `[[bin]]` through its
invariant, and another holds the package seeds to the document grammar. The tracked corpus is not the output of `cargo
afl cmin`; `cargo afl tmin` reduces a retained crash or hang.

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
boundary, which no target covers: pulling filesystem input loading into a lexer, parser,
or formatter target would mix a different boundary into that target's invariant.

Install the pinned driver and run one target:

```sh
cd /path/to/wizards-ink
cargo install --locked --version 0.18.2 cargo-afl
cargo fetch --manifest-path fuzz/Cargo.toml --locked
python3 scripts/fuzz_matrix.py --target lexer --seconds-per-target 300
```

Omit `--target` to run every target; repeat it to pick several; `--jobs N` fuzzes N targets side by side.
Each campaign also starts from the corpus kept under `--corpus` (`~/wizzy-fuzz-corpus` by default, outside the
tree), and its queue, minimised by `cargo afl cmin`, replaces that corpus afterwards. A choice seed is two bytes,
the statement count and the first statement's form, so it names the simplest program with that form.
`engine_parties` runs with the custom mutator in `fuzz/mutator` only (`AFL_CUSTOM_MUTATOR_ONLY`): it runs the
generator to learn the bound of each draw an input makes, then redraws one choice, redraws or splices everything
after one, or deletes or repeats a run, and drops what no draw reads, so a redraw always changes the program. The script builds offline
with `cargo afl build --locked --profile fuzz` (optimized, assertions kept), instrumenting this
repository's crates and no dependency (`scripts/fuzz_rustc.py`), then fuzzes each target from its seeds for
`--seconds-per-target` under a wall-clock deadline that kills the whole process group. The run
fails when the build fails, a campaign does not run its full time, or AFL saves any crash
or hang. It exits zero and writes `target/fuzz-matrix/execution.json` with status `pass` only
when all of that holds. The report lists each target's requested and actual run seconds,
executions and executions per second, corpus count, new paths and coverage, the kept corpus, crashes and hangs. AFL's output is under
`target/fuzz-matrix/targets/<target>/afl-output/default/`.

A crash of `backend_differential` or `engine_parties` is written beside itself as the program it
generates (`<crash>.wzi`) and reduced by `wzi reduce` to `<crash>_reduced.wzi`, judged by
`fuzz/examples/triage.rs` to fail with the same first line. When a run finds any other crash or hang, reproduce it from that directory, reduce it with `cargo afl
tmin`, then add one stable reproducer to `fuzz/regressions/<target>/`. The crate's seed test
(part of `cargo test --workspace`, the commit tier) replays every seed and regression of every target
against the target's invariant in `src/lib.rs`, so the fix is held on every change. Keep a separate fixture only for a distinct root cause or
invariant.

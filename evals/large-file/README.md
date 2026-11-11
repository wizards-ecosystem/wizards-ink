# Large file

`main.wzi` shifts every byte of `<directory>/input.bin` by 13 (mod 256) into
`output.bin` and prints the byte count and an FNV-1a checksum, reading and writing
through a root-bound directory capability in 64 KiB chunks. Memory holds one chunk, so the
peak does not grow with the input.

`run.py` generates inputs of N and 4N bytes, runs the program on each, compares the output
file and the printed line with an independent computation, and fails when the larger run's
peak memory exceeds the smaller's by more than a quarter plus a fixed allowance. Run it
against a release build:

    cargo build --release -p wzi
    python evals/large-file/run.py --wzi target/release/wzi

`crates/wizc/tests/host_files.rs` checks the same exactness on a small input on both
backends.

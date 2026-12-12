# ADR-0215: Standard output and input are exact byte streams

- Status: accepted
- Date: 2026-11-16
- Extends: [ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md) (one gap, its smallest
  answer), [ADR-0083](0083-one-runtime-driver.md) (each new host request is a driver request with a
  simulated twin)

## Problem

A Wizzy program could not write standard output without a newline or read standard input except by
lines. `print` appends `"\n"` (`interp/builtins.rs`), and `io.read_line` returns one line with its
`\n` or `\r\n` removed; nothing else reads standard input. `wzi run` hands the driver Rust's standard
output, which holds a line until it ends, so even exact text would wait in the buffer.

That blocks two programs the self-hosted compiler needs. A language server over stdio frames every
message as `Content-Length: n`, a blank line, and `n` bytes with no newline after them, in both
directions. A compiler that writes its output to standard output has to write bytes, some of which
are not UTF-8.

## Program

A language server's framing, as the corpus runs it in
[`a_framed_request_gets_a_framed_reply.wzi`](../../crates/wizc/tests/programs/stdio/a_framed_request_gets_a_framed_reply.wzi):

```wzi no-parse
fn receive() -> String? uses io {
    var length = 0
    loop {
        match io.read_line() {
            Some(line) => {
                if line == "" {
                    break
                }
                if line.starts_with("Content-Length: ") {
                    length = content_length(line)
                }
            }
            None => return None
        }
    }
    match io.read_bytes(length) {
        Some(body) => {
            match body.decode_utf8() {
                Ok(text) => Some(text)
                Err(_) => None
            }
        }
        None => None
    }
}

fn send(body: String) uses io {
    io.write("Content-Length: {body.byte_count()}\r\n\r\n")
    io.write(body)
    io.flush()
}
```

[`bytes_that_are_not_utf8_pass_through_exactly.wzi`](../../crates/wizc/tests/programs/stdio/bytes_that_are_not_utf8_pass_through_exactly.wzi)
reads four bytes that are not UTF-8 and writes them back unchanged;
[`input_that_ends_mid_read_gives_what_remains.wzi`](../../crates/wizc/tests/programs/stdio/input_that_ends_mid_read_gives_what_remains.wzi)
asks for more than remains; and
[`read_line_and_read_bytes_read_one_stream.wzi`](../../crates/wizc/tests/programs/stdio/read_line_and_read_bytes_read_one_stream.wzi)
interleaves the two reads through a `Console`.

## Decision

**`std.io` gains four calls, each with an ambient form and a `Console` form, all carrying `io`:
`io.write(String)` and `io.write_bytes(Bytes)` put exactly those bytes on standard output;
`io.flush()` delivers what the host holds; and `io.read_bytes(n: Int) -> Bytes?` returns exactly `n`
bytes of standard input, fewer only when input ends first, and `None` when it has already ended.**
`io.read_bytes(0)` is an empty `Some`, and a negative count traps. `io.read_line` and `io.read_bytes`
consume one stream. The end of a run flushes standard output, as it did. `print`, `io.print`,
`io.eprint` and `io.read_line` do not change. The driver's standard output takes bytes, and it gains
two requests, a flush and a read of `n` bytes. The simulation driver's standard input and output are
byte streams: `read_line` takes bytes up to the next `\n` and refuses a line that is not UTF-8 as the
host does, every write, flush and read is a host request in the trace with its outcome, and a replay
answers from the same bytes.

## Rejected

- **A newline flag on `print`.** One function would then mean two things, and `print` is the call
  every first program writes; its job is a line.
- **Reading up to `n` bytes, the POSIX `read`.** Every framed reader would loop until it had `n`,
  and the short read it handles depends on the host's pipe buffering, so a simulated run and a real
  one would take different paths through the same program. A program that wants what is available has
  no use for it yet; one would be a separate call.
- **Flushing after every exact write.** A compiler writing a large output in pieces would pay a host
  call each time, and a reader that needs the reply now is better served by saying so once.
- **An end-of-input query.** `None` from either read already says it, and a query that is true before
  the next read is a race on a pipe.
- **Only text, no `write_bytes`.** Compiler output and binary protocols are bytes, and `String` holds
  only UTF-8.

## Interactions

- **Memory:** `io.read_bytes` allocates the bytes it returns, at most `n` and at most what input holds;
  the host side reads into a growing buffer and never reserves `n` up front.
- **Effects:** all four carry `io`, like `print`, and need no new effect.
- **Authority:** the `Console` forms are the capability-passing twins, as for `print` and `read_line`.
- **Concurrency:** both reads may suspend, like `read_line`; writes and flushes do not.
- **Tooling:** the corpus runner seeds standard input with `// stdin:` lines and compares standard
  output as bytes. The observation report gains the flush and stdin-read operations.
- **Native and component boundaries:** none; these are host requests through the driver.
- **Self-hosting:** this is gap G1 of the M4 scoping. A Wizzy language server and a Wizzy compiler
  writing to standard output need nothing more from standard streams.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). Additive: no program changes
meaning. A fault-matrix world still names standard input as lines; each becomes its bytes and a `\n`
when it has none, and the facts report what remains as text.

## Acceptance

`cargo test -p wizc --test corpus`: the four programs in `crates/wizc/tests/programs/stdio/` run on the
VM, the native tier and the tree walker's shared builtins with their recorded bytes.

## Rationale

Every language that serves stdio protocols has these four: Go's `os.Stdout.Write`, `bufio` and
`io.ReadFull`, Rust's `write_all`, `flush` and `read_exact`, Python's `sys.stdout.buffer` and
`read(n)`. Exact-`n` reading is `io.ReadFull` and `read_exact`, which is what framed protocols use;
the language server protocol's base protocol is a header block then exactly `Content-Length` bytes.
These are described from prior knowledge and were not re-read for this record.

## Revisit if

- A program needs to read what is available without blocking for `n`, such as an interactive filter.
- Standard error needs the same exactness for bytes; today `io.eprint` is exact text.

**Amended 2026-12-07.** `io.read_line` no longer panics on a line that is not UTF-8: it is a
`Result<String?, Utf8Error>`, `Ok(None)` once input has ended and `Err(Utf8Error(at))` for such a
line, `at` its first bad byte's offset in the line, so input the program does not control is an error it
handles, not a bug. The line's bytes are consumed and nothing is replaced, so the next call reads the next
line; a program that wants those bytes reads with `io.read_bytes`. End of input stays a value, not an
error, as Rust's `BufRead::read_line` answers `Ok(0)` and its `lines()` an `InvalidData` error per bad
line, and `while let Some(line) = try io.read_line()` reads every line with one `try`. A host that cannot
read standard input still panics.

**Amended 2026-12-12.** `io.read_until(byte: Byte, n: Int) -> Bytes?`, with its `Console` form, is
`io.read_bytes(n)` that stops after the first `byte` it reads: a line of bytes of bounded length in one
call, where a reader of protocol lines had made one host request per byte. It is exact in the same
sense: what it returns depends only on the bytes of input, never on how the host's pipe delivers them.
The bound keeps untrusted input from growing a line without limit; Rust's `BufRead::read_until` and Go's
`bufio.Reader.ReadSlice` are the unbounded and buffer-bounded forms of the same call.

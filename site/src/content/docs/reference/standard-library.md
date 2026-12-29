---
title: Standard library
description: The prelude and each standard module, with the effect it carries; every signature is in the generated prelude inventory.
sidebar:
  order: 4
---

The prelude needs no import. A module is imported as `import std.<module>`, which binds
`<module>`, or `import std.<module> as <name>`. A function that calls an operation declares
the operation's effect in its `uses` clause, which is also what `wzi capabilities` reports.
The exact signature, effect and behavior facts of every prelude function and host operation
are in the [prelude inventory](../spec/prelude-inventory/), generated from the compiler's
tables.

| Module        | What it holds                                                                                                                                                                                            | Effect                                                 |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------ |
| prelude       | `print`, `panic`, `exit`, `List`, `Map`, `Set`, `Deque`, `Heap`, `Bytes`, `Option`, `Result`, strings, the numeric types and conversions, ranges, `channel`, `delegate`, `receive`, `revocable`, `Fault` | `io` for `print`, `proc` for `exit`, otherwise none    |
| `std.io`      | Standard output, standard error and input, and whether each is a terminal; `console(caps)`                                                                                                               | `io`                                                   |
| `std.fs`      | Text and byte reads and writes, existence, listing, metadata, canonical paths, the `File` resource; `read_only` and `read_write` narrow to a `Dir`                                                       | `fs.read`, `fs.write`                                  |
| `std.env`     | Program arguments and environment variables; `vars(caps)`                                                                                                                                                | `env`                                                  |
| `std.time`    | The clock and sleeping; `clock(caps)`                                                                                                                                                                    | `time`                                                 |
| `std.random`  | Random draws, replayed by `wzi run --seed`; `source(caps)`                                                                                                                                               | `random`                                               |
| `std.secrets` | Tokens, keys and bounded integers from the host's secure source, held as `Secret`; `source(caps)`                                                                                                        | `secrets`                                              |
| `std.net`     | TCP connections and listeners through a `Host` from `host(caps, name)`; `Socket` and `Listener` are resources                                                                                            | `net.connect`, `net.listen`                            |
| `std.process` | Child processes and their pipes; `runner(caps)`; `Child` and `Pipe` are resources                                                                                                                        | `process`                                              |
| `std.num`     | `wrapping_` and `saturating_` arithmetic, raw-float bits                                                                                                                                                 | none                                                   |
| `std.bytes`   | Endian reads and writes on `Bytes`, such as `bytes.read_uint32_be(data, 0)`                                                                                                                              | none                                                   |
| `std.json`    | `json.parse<T>`, `json.write<T>`, `json.message`, `json.Value`; encodings derived from declarations                                                                                                      | none                                                   |
| `std.http`    | `http.serve(caps, listener, handler)` for effectful handlers, `http.serve(listener, handler)` for authority-free handlers, `http.send`, `http.get` and `http.post_text` through an `http.Endpoint`       | `net.connect`, `net.listen`, and the handler's effects |
| `std.crypto`  | `sha256`, `sha512`, `hmac_sha256`, `ed25519_sign`, `ed25519_verify`, `ed25519_public_key` and an incremental `Sha256`                                                                                    | none                                                   |
| `std.date`    | Civil UTC dates: `from_unix`, `to_unix`, `format` and `parse` (RFC 3339), `weekday`, `is_leap`                                                                                                           | none                                                   |
| `std.unicode` | `width(text)`, the display width                                                                                                                                                                         | none                                                   |
| `std.math`    | `sin`, `cos`, `tan`, `exp`, `ln`, `pow`, `floor`, `ceil`, `pi`, `e` and more, with `checked_` forms                                                                                                      | none                                                   |

`std.json`, `std.http`, `std.crypto`, `std.date`, `std.unicode` and `std.math` are written in Wizzy
and compiled with the program that imports them.

## Behavior to know

- **HTTP.** `http.send(endpoint, request)` sends custom headers and a byte body, and returns the
  response even for a redirect or error status. The client sets the host and frames the message.
  `http.get` and `http.post_text` follow redirects within the endpoint. Both client and server
  read chunked bodies up to 1 MiB. [HTTP framing and limits](../spec/09-modules/).
- **JSON.** Every struct and enum declared in a module that imports `std.json`, and whose
  parts have an encoding, gets one; `as "key"` on a field names its key. Integers keep
  their exact value, `Bytes` is an array of byte values, a field that is `None` is left out
  and reads back from an absent key or `null`, any other `None` is `null`, and an optional
  value whose own encoding can be `null` is `{"Some": value}`. Functions, task and channel
  handles, resources, opaque types, tuples, raw floats and maps with non-`String` keys have
  none. Generic code bounds `T: json.Json`. The rules are
  [chapter 10](../spec/10-traits/#derived-json).
- **Secrets.** A `Secret` shows as `<redacted>`, has no `==` and is zeroed when freed.
  `secrets.equal` compares two in full; `secrets.expose` is the way to its text.
- **Signing.** An Ed25519 private key is a 32-byte seed held as a `Secret`, and a new one is
  `secrets.bytes(32)`. `crypto.ed25519_public_key(seed)` is its 32-byte public key and
  `crypto.ed25519_sign(seed, message)` its 64-byte signature, as RFC 8032 defines them, with no
  context or prehash; `ed25519_verify(key, message, signature)` checks one. The first two panic on a
  seed of any other length. Signing is not constant-time, and
  the seed's bytes, once read out of the `Secret` to sign, stay in memory without being zeroed, as
  does the key material derived from them: sign where other parties cannot time the call or read
  the process's memory.
- **Network.** `net.host(caps, name)` names a host and never resolves it. By default, a name
  cannot reach a loopback or private address. For a local service, grant its name and port
  with `--allow net.connect:private@localhost:8080`. This grant still excludes link-local
  addresses. A literal address reaches only itself. `net.read(&socket, max)` returns at most `max` bytes, and an empty read is the
  end of the stream; `net.write` returns the count the host took. Connections are plain TCP; put a TLS
  proxy in front where you need encryption.
- **HTTP.** `http.serve` answers each connection on its own task, and a handler that panics
  answers 500 for that connection. The module speaks HTTP over plain TCP. A client follows a
  redirect only to the same `http` host and port. `http.Error` is `RateLimited(retry_after_ms)`, `Timeout`, `Decode`,
  `Invalid` or `Denied`.
- **Paths.** `fs.canonical(dir, path)` follows every link along `path` and answers where it
  leads, as names below `dir` joined by `/`, and `.` for `dir` itself. A link that leads
  outside `dir` is `Denied`, never an outside path. `fs.canonical_entry(dir, path)` resolves
  the directory part the same way and keeps the last name as written, unfollowed and
  possibly not yet existing. Without a `Dir` both answer an absolute host path, which on
  Windows is an ordinary `C:\` path where that form names the same file and keeps its
  `\\?\` prefix otherwise. A missing
  name is `NotFound`; a loop of links or a file where a directory belongs is `Other`; a
  name that is not UTF-8 is `Unsupported`. The `Dir` form answers alike on every host and
  keeps the case you wrote; the forms without one follow the host: a host that ignores case
  answers the case on disk, and Windows resolves `..` as text before a link in front of it.
  On Windows the entry form without a `Dir` refuses a last name ending in a dot or space,
  holding a `:`, or naming a device such as `nul`.
- **Terminals.** `io.is_terminal(stream)` says whether `io.Stream.Input`, `Output` or
  `Error` is a terminal, under the same `io` effect as reading or writing it. Output that is
  captured, as `wzi test` captures a test's, is never a terminal. A simulated host answers
  `false` unless its world lists the stream under `terminals`.
- **Dates.** Every date is civil UTC
  ([ADR-0201](../../design/decisions/0201-std-date-is-civil-utc-arithmetic/)).

---
title: Standard library
description: The prelude, the host modules and the effect each one carries, std.json, std.crypto, std.date, std.http, and what the library does not contain yet.
sidebar:
  order: 4
---

The standard library today is a prelude, the host modules, the numeric modules `std.num` and `std.bytes`, `std.json`, `std.crypto`, `std.date`, and `std.http`. The prelude is available
without an import: collections (`List`, `Map`, `Set`, `Deque`, `Heap`), `Option` and
`Result`, strings, binary data (`Bytes`), numeric operations, ranges, channels, and the
common helpers. The numeric operations cover `Int`, `Float`, the fixed-width integers
`Int8` to `Int128` and `Uint8` to `Uint128`, and the raw floats `Float32` and `Float64`: a
conversion named after each type, such as `Uint8(n)`, with its `checked_` partner, the
`checked_` arithmetic family, and `count_ones` on every integer. `Bytes` is contiguous
binary data indexed by `Byte`: `Bytes()`, `to_bytes` (a `List<Byte>` as bytes, so
`[0x89, 0x50].to_bytes()`), `push`, `concat`, `len`, `get`, indexing and O(1) slicing, and the checked UTF-8 pair `encode_utf8` and
`decode_utf8`, which returns `Result<String, Utf8Error>`. The helpers that take a callback
(`map`, `filter`, `sort_by_key`, `count`, `all`, `any`, `pop_front_while`, and `pop_back_while`)
are ordinary Wizzy functions in the prelude, so a callback passed to them may suspend like
any other code. So are the collection helpers `sum`, `last`, `reversed`, `to_set`,
`to_list` (a range's integers as a list), `insert_if_absent` (a map entry that starts a
group), and `inner` (the value inside a `Desc`, which makes `Heap<Desc<T>>` a max-heap).
These generic helpers take copyable elements. List `map` is the exception on its output side:
its callback may return a resource, so `paths.map(open)` builds a list of handles, and
`map` on an optional value takes a resource too, since it uses its one value once. A list of
resources is consumed with `for`
([chapter 10 of the specification](../spec/10-traits/#copyable-and-resource-parameters)).
The read-only queries whose receiver may hold a resource take it as a `read` parameter, so
they leave it with the caller: `len` on `List`, `Deque` and `Map`, `contains_key` and `keys`
on `Map`, `is_some` and `is_none` on `Option`, and `is_ok` and `is_err` on `Result`
([chapter 5 of the specification](../spec/05-functions/#read-parameters)).

`supervise` returns the compiler's own `Fault`, with its built-in accessors `kind`, `message`,
`summary`, `report`, `site`, `restarts`, `suppressed` and `propagate`, and
takes the `Restart` policy that `restart(limit: n)` builds.

The host modules are imported with `import std.<module>`, which binds `<module>`, or
`import std.<module> as <name>` to bind another name. Each declares the
effect its operations carry, which is what appears in a `uses` clause and in the
`wzi capabilities` report:

| Module        | What it provides                                                                         | Effect                      |
| ------------- | ---------------------------------------------------------------------------------------- | --------------------------- |
| `std.io`      | Standard output and standard error                                                       | `io`                        |
| `std.fs`      | File reads and writes as text or bytes, existence, and directory listing                 | `fs.read`, `fs.write`       |
| `std.env`     | Program arguments and environment variables                                              | `env`                       |
| `std.time`    | The clock and sleeping                                                                   | `time`                      |
| `std.random`  | Seedable random draws, replayable by the runner                                          | `random`                    |
| `std.secrets` | Tokens, keys and bounded integers from the host's secure source, held as `Secret` values | `secrets`                   |
| `std.net`     | TCP connections and listeners, admitted at the address each one reaches                  | `net.connect`, `net.listen` |
| `std.process` | Starting child processes and reading and writing their pipes                             | `process`                   |

Two modules hold the numeric operations most programs never call. They need no effect, and
each call names the value as its first argument:

| Module      | What it provides                                                                                                                                                                                        |
| ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `std.num`   | The `wrapping_` and `saturating_` arithmetic families, such as `num.wrapping_add(a, b)`, and `to_bits`, `from_bits` and `total_key` for raw floats                                                      |
| `std.bytes` | Endian reads and writes on `Bytes`, `read_T_E`, `write_T_E` and `push_T_E`, for every integer width but `Byte` and both raw floats, such as `bytes.read_uint32_be(data, 0)` (no order suffix on `int8`) |

`std.json` reads and writes JSON. It is written in Wizzy, needs no effect, and is
imported like the host modules, `import std.json`:

| Operation                                      | What it does                                                            |
| ---------------------------------------------- | ----------------------------------------------------------------------- |
| `json.parse<T>(text) -> Result<T, json.Error>` | Reads a document as `T`                                                 |
| `json.write<T>(value) -> String`               | Writes `value` as a document                                            |
| `json.message(error) -> String`                | The error as one line: `users[1].user_name: expected String, found Int` |
| `json.Value`                                   | A document of any shape, with each number kept as its token's text      |

Every struct and enum declared in a module that imports `std.json`, and whose parts have
an encoding, gets one from its declaration, with
`as "key"` on a field naming the key it is written under. Integers keep their exact value
at every width, `Bytes` is an array of its byte values from 0 to 255, `None` is `null`, and an optional value whose own encoding can be `null`
is written `{"Some": value}`. Functions, task and channel handles, resources, opaque types,
tuples, raw floats and maps with non-`String` keys have no encoding. Generic code that
writes or reads a `T` bounds it with `T: json.Json`. The encodings, reading rules and
errors are specified in [chapter 10 of the specification](../spec/10-traits/#derived-json).

`std.secrets` mints and handles the opaque `Secret`, which shows as `<redacted>`, has no `==`
and is zeroed when freed: `secrets.token(n)`, `secrets.bytes(n)` and `secrets.int(low, high)`
carry the effect `secrets` and take a `secrets.Source` when they are handed one, while
`secrets.wrap`, `secrets.equal` and `secrets.expose` carry none. Compare two secrets with
`secrets.equal`, which reads both in full. [Chapter 13 of the
specification](../spec/13-effects/#secrets) has the whole surface.

`std.crypto` is written in Wizzy, needs no effect, and is imported with `import std.crypto`:
`crypto.sha256(data)` and `crypto.hmac_sha256(key, data)` answer 32 bytes, and an incremental
`crypto.Sha256` from `crypto.sha256_start()` takes `update(&hash, data)` and `finish(hash)`.
The published SHA-256 and HMAC-SHA256 vectors are `test` blocks in the module.

`std.date` is written in Wizzy, needs no effect, and is imported with `import std.date`. It does arithmetic
on timestamps the program already holds; the clock stays `std.time`. A `date.Date` is a `year`, `month` and
`day` of the proleptic Gregorian calendar, and a `date.DateTime` adds `hour`, `minute` and `second` of UTC under
the field `civil`. `date.from_unix(seconds)` and `date.to_unix(moment)` convert to and from seconds since
1970-01-01T00:00:00Z, and negative seconds and years before 1 work. `date.is_leap(year)`,
`date.days_in_month(year, month)` and `date.weekday(civil)` (1 for Monday to 7 for Sunday) answer calendar
questions. `date.format(moment)` writes RFC 3339 text such as `2026-11-14T07:05:09Z`, which fits years 0 to 9999.
`date.parse(text)` reads RFC 3339 with `Z` or a numeric offset, normalizes it to UTC, and returns
`Result<date.DateTime, date.Error>`: `Shape` for text that is not a timestamp, `OutOfRange(field)` for a field
such as the month or the second, and `Trailing` for text after the timestamp. It reads and drops a fraction of
a second, refuses a second of 60 because there are no leap seconds, and refuses a result whose UTC year is
outside 0 to 9999. There are no time zones, locales or durations;
[ADR-0201](../../design/decisions/0201-std-date-is-civil-utc-arithmetic/) records why.

`std.net` opens TCP connections and listeners. `net.host(caps, "example.com")` names a host and never resolves it,
`net.connect(host, port)` carries `net.connect`, and `net.listen(host, 8080)`
and `net.accept(&listener)` carry `net.listen`; both take a `net.Host` that holds the right for that port, and
a socket or listener from a revoked host refuses every later call. `net.read(&socket, max)` returns at most `max` bytes, an
empty read is the end of the stream, and `net.write(&socket, data)` returns the count the host took, so a
loop finishes a large write. A `Socket` or `Listener` is a resource: `close` it, or leave the scope that owns
it. Each parking call suspends its task and no other. A name never reaches a loopback, private or link-local
address; write the address as the host to reach one. `--allow net.connect:api.example.com:443` and
`--allow net.listen:127.0.0.1:8080` bound a launch to one endpoint. There is no TLS.

`std.http` is written in Wizzy over `std.net`. `http.serve(listener, handler)` answers each connection in its
own task with a `Response` the handler built from a `Request`; a handler that panics answers 500 for its
connection. `http.get(endpoint, "/v1/report")` and `http.post_text(endpoint, target, body)` return the body of
a 2xx answer as `Result<String, http.Error>`, where an `http.Endpoint` is made by
`http.endpoint(scheme, host, port, path_prefix)`, which keeps the host narrowed to that port and
does not let a holder read it back, and a redirect is followed only to the same host and port
and under the same prefix. The error is `RateLimited(retry_after_ms)`, `Timeout`, `Decode`, `Invalid` or
`Denied`. `examples/v0.3/http_service.wzi` serves `/greet` and `/health`, and mints one session token with `std.secrets` inside
`supervise` at start so `/preview` can verify the `x-preview-token` header against it.

The exact signature of every prelude function and module operation, with its effect and
behavior facts, is in the generated [prelude inventory](../spec/prelude-inventory/),
which is regenerated from the compiler's own tables, not compared with them by a test.

`fs.File`, `process.Child`, `process.Pipe`, `net.Listener` and `net.Socket` are resources, and
`fs.read_text` and `fs.read_bytes` open and close in one call. Not in the library today: TLS and package APIs. Each arrives with its effect namespace at the milestone named on the
[roadmap](../../project/roadmap/).

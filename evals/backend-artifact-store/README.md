# Backend artifact store

This program builds artifacts from two text dependencies, checks the stored contents,
and publishes a release only after both dependency tasks succeed. It exercises current
Wizzy resources, scoped tasks, channels, an interface, a resource moved between tasks,
errors and file operations. Dependencies and
releases are read and written as text; each artifact is encoded to `Bytes` and written,
read back and compared with `fs.write_bytes` and `fs.read_bytes`. The ordinary CLI
and finite VM fault scenarios were last run for the
[implementation record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/backend-artifact-store-2026-10-11.md).
The corpus runner (`crates/wizc/tests/corpus.rs`) checks it, runs every `test` block on the
VM and runs `main` against `main.stdout` on the VM and the native tier, with the four
dependency files and the two output directories below supplied by the simulation, as the
program's opening comments declare; both requests publish.

Each request has a caller-supplied immutable key. An existing artifact with exactly the
expected contents is a cache hit. Different contents under the same key reject the
request. A missing artifact is written and read back before the release is written.
Other requests can still complete after an ordinary dependency error.

`serve` handles the same requests with each `build` inside `supervise`, so a request
whose handling panics ends that request alone. The supervisor prints
`result <id> faulted: <message>` and the next request proceeds. The test
`backend supervised` has the simulation inject a failure at every host operation of that
run; each failure inside a request's domain faults that request, and the other requests
publish.

Each dependency task owns a resource containing its result and a capacity-one completion
channel. Leaving the task's scope closes that resource and sends the result to the parent.
The parent waits for both
tasks and consumes both completions before publishing. Cleanup therefore performs work
the application needs; its printed markers are observations of particular steps.

Each request names the format of its artifact. The `Codec` interface has two explicit
conformances: `LineCodec` writes `artifact <key>`, then each dependency on its own line;
`FrameCodec` writes `artifact <key> framed`, then each dependency as `<byte count>:<text>`
on its own line, so the body determines both dependency texts. `open_upload` is generic
over `C: Codec` and encodes the body through that bound; `build` selects the conformance
from the request's `Format`.

The encoded body travels in an `Upload` resource. Every artifact and release write happens
on one writer task, which `run_requests` starts for the whole run. After both dependencies
are ready, `build` opens an upload and sends it over a rendezvous channel to the writer;
the send moves it, so the requesting task can no longer use it. The writer publishes from
the upload, the upload closes when the writer is done with it, and only then does the
writer send the outcome back. A writer that is cancelled while it holds an upload, or a
channel dropped with an upload still buffered, closes it once. The upload's close does no
host work beyond its marker: the obligation it carries is the write permission for one
request, which ends exactly once.

The normal entry reads `deps/base`, `deps/util`, `deps/shared` and `deps/other` relative
to its working directory. It writes artifacts below `artifacts/` and release records
below `releases/`. Those directories must already exist. The program's named tests
provide additional cache and dependency-failure scenarios, and the panic, cancellation,
upload-handoff and bounded-execution ones run inside `supervise` and assert that the fault
is contained with its message and, where a pending read is abandoned, that its cleanup
handed back the abandoned outcome. The normal entry uses the
line format for `alpha` and the framed format for `beta`.

For the normal entry, create a fresh working directory with these text files and two
empty output directories. The four input files contain no trailing newline:

| File | Contents |
| --- | --- |
| `deps/base` | `base=2` |
| `deps/util` | `util=3` |
| `deps/shared` | `shared=5` |
| `deps/other` | `other=7` |

From that directory, run `wzi run <absolute-path-to-main.wzi> --allow fs --allow io`.
Create `artifacts/` and `releases/` before running. In the retained CLI run, each request
printed its begin message, each dependency's enter/retire/close messages,
`upload open` and `upload close` for the request, then `result alpha published` or
`result beta published`. The artifact files contained
`artifact alpha-v1\nbase=2\nutil=3\n` and `artifact beta-v1 framed\n8:shared=5\n7:other=7\n`;
the release files contained `release alpha\nalpha-v1\n` and `release beta\nbeta-v1\n`.
Here `\n` denotes a newline. All eight final files and the message ordering matched
independent expectations. A second run can reuse the stored contents. If a request
prints `rejected`, check its dependency files, output directories and existing artifact
contents before retrying.

Keys are identifiers supplied by the caller, not content hashes. The line format assumes
these finite inputs and does not uniquely encode arbitrary pairs of dependency strings;
the framed format does, for a given key.
The program does not provide filesystem transactions, durable commits or rollback after
an operating-system write failure. Its independent simulator assessment covers the
specified requests and host operations; it is not a general publication policy for
unrelated programs.

# Backend artifact store

This program builds artifacts from two text dependencies, checks the stored contents,
and publishes a release only after both dependency tasks succeed. It exercises current
Wizzy resources, scoped tasks, channels, errors and file operations. Dependencies and
releases are read and written as text; each artifact is encoded to `Bytes` and written,
read back and compared with `fs.write_bytes` and `fs.read_bytes`. The ordinary CLI
and finite VM fault scenarios are tested in the
[implementation record](../../docs/research/backend-artifact-store-2026-10-11.md).

Each request has a caller-supplied immutable key. An existing artifact with exactly the
expected contents is a cache hit. Different contents under the same key reject the
request. A missing artifact is written and read back before the release is written.
Other requests can still complete after an ordinary dependency error.

Each dependency task owns a resource containing its result and a capacity-one completion
channel. Leaving the task's scope closes that resource and sends the result to the parent.
The parent waits for both
tasks and consumes both completions before publishing. Cleanup therefore performs work
the application needs; its printed markers are observations of particular steps.

The normal entry reads `deps/base`, `deps/util`, `deps/shared` and `deps/other` relative
to its working directory. It writes artifacts below `artifacts/` and release records
below `releases/`. Those directories must already exist. The program's named tests
provide additional cache, dependency-failure, cancellation, panic and bounded-execution
scenarios for the compiler's simulation API.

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
printed its begin message, each dependency's enter/retire/close messages, then
`result alpha published` or `result beta published`. The artifact files contained
`artifact alpha-v1\nbase=2\nutil=3\n` and `artifact beta-v1\nshared=5\nother=7\n`;
the release files contained `release alpha\nalpha-v1\n` and `release beta\nbeta-v1\n`.
Here `\n` denotes a newline. All eight final files and the message ordering matched
independent expectations. A second run can reuse the stored contents. If a request
prints `rejected`, check its dependency files, output directories and existing artifact
contents before retrying.

Keys are identifiers supplied by the caller, not content hashes. The text format assumes
these finite inputs and does not uniquely encode arbitrary pairs of dependency strings.
The program does not provide filesystem transactions, durable commits or rollback after
an operating-system write failure. Its independent simulator assessment covers the
specified requests and host operations; it is not a general publication policy for
unrelated programs.

# Evaluate Wizzy in ten minutes

Four programs show what Wizzy does today: a backend service, a package that holds less authority
than its caller, an algorithm suite, and the compiler written in Wizzy. Each section gives the
command and the output a run printed. Nothing here needs an account.

The source repository is not public yet. Until it is, this page is for people who already have access.

You need x86-64 Linux, Git, Python 3, `curl` and the `wzi` command. Every command runs from the
root of the checkout unless a line changes directory:

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
```

Get `wzi` from a [release archive](https://github.com/wizards-ecosystem/wizards-ink/releases) if
that page lists one. Otherwise [build it](../site/src/content/docs/learn/installation.md) with
`cargo install --path crates/wzi --locked`. The first build compiles every dependency and is not part
of the ten minutes: it took three to four minutes on six cores of a desktop.

## How the parts connect

![Source goes through the query compiler, which infers effects and authority; package approval and the launch check that authority before the program runs on the VM or as native code, and tools ask the same compiler](assets/architecture.svg)

The compiler reads source once and answers every question from the same analysis. A function's
*effects* are the kinds of authority it can use, such as `fs.read`; the compiler infers them from
what the function calls and captures. A package install and a launch compare that computed
authority with what you allow, before any of the program runs.

## 1. A backend service

[http_service.wzi](../examples/v0.3/http_service.wzi) answers HTTP requests. Each request runs
under `supervise`, so a handler that fails ends its own request and not the service. Start it with
the three kinds of authority it uses:

```sh
wzi run examples/v0.3/http_service.wzi --allow io --allow secrets \
  --allow net.listen:127.0.0.1:8080
```

```text
listening on :8080
preview token -z_XwDjsZa36EJ6dNLujUv485gkE89ylxo3ONUYBI1s
```

In a second terminal:

```text
$ curl 'http://127.0.0.1:8080/greet?name=Ada'
{"name":"Ada","message":"Hello, Ada!"}
$ curl http://127.0.0.1:8080/preview
a preview token is required
$ curl -H 'x-preview-token: <the token printed at start>' http://127.0.0.1:8080/preview
preview preview
```

Stop it with Ctrl-C. Now leave out the grant for the port:

```text
$ wzi run examples/v0.3/http_service.wzi --allow io --allow secrets
error: this program uses net.listen, which you did not allow
  = help: add --allow net.listen, or drop the flags for an open launch
```

The launch is refused before `main` runs. [The artifact store](../evals/backend-artifact-store/README.md)
is a longer backend program with its own tests.

## 2. A package with less authority than its caller

[This program](../evals/package-interop/narrowed/src/main.wzi) may read and write a directory and
reach one port. It hands a third-party package a read-only directory and that one port, then takes
both back. Give it a port to talk to:

```sh
cd evals/package-interop/narrowed
python3 -m http.server 8099 --bind 127.0.0.1 &
echo 8099 > data/port.txt
```

**Permit.** The package reads the directory, and is refused everything else, though the program
around it holds more:

```text
$ wzi run --allow io --allow fs.read:./data --allow fs.write:./data --allow net.connect:127.0.0.1:8099
read: read 3 rows
callback: read 3 rows
outside: refused by HostEnforcement: needs fs.read, holds fs.read beneath its directory, which does not hold "../secret.txt"
write: refused by HostEnforcement: needs fs.write, holds fs.read
send: sent 8 bytes
other port: refused by HostEnforcement
read after revoking: refused by HostEnforcement: needs fs.read, holds nothing: it was revoked
callback after revoking: refused by HostEnforcement: needs fs.read, holds nothing: it was revoked
send after revoking: refused by HostEnforcement
closed lease
cancelled work contained
```

The last two lines are cancellation and cleanup: a task held a resource when its sibling failed, and
the resource was closed.

**Deny.** With only the console allowed, nothing runs:

```text
$ wzi run --allow io
error: this program uses fs.read, fs.write, net.connect, which you did not allow
  = help: add --allow fs.read --allow fs.write --allow net.connect, or drop the flags for an open launch
```

Stop the listener with `kill %1`, remove `data/port.txt` and return to the root of the checkout.

**Change.** An update that gives a dependency more authority is a decision for you. Make a package whose
public function reserves `env` without using it, an app that refuses new inferred authority, and then a
version of the package that reads the program's arguments:

```sh
mkdir -p /tmp/wizzy-demo/kit/src
cd /tmp/wizzy-demo
cat > kit/wzi.toml <<'END'
[package]
name = "kit"
version = "1.0.0"
END
cat > kit/src/kit.wzi <<'END'
pub fn greet(name: String) -> String uses env {
    "hello, {name}"
}
END
(cd kit && wzi publish --registry ../registry)

wzi new app
cat >> app/wzi.toml <<'END'

[registries]
main = { path = "../registry" }

[policy]
inferred = "deny"
END
(cd app && wzi add kit)

sed -i 's/1.0.0/1.1.0/' kit/wzi.toml
cat > kit/src/kit.wzi <<'END'
import std.env

pub fn greet(name: String) -> String uses env {
    "hello, {name}, one of {env.args().len()}"
}
END
(cd kit && wzi publish --registry ../registry)
(cd app && wzi update kit)
```

```text
kit 1.1.0 (was 1.0.0)  required by: app -> kit
  inferred   +env  DENY
  artifacts  +tree 6791da9ea862b8135f2d6c43c4c24cc2a01c6a17856a14be88b314b4b3840cbd, -tree 5965a613ecc17e930af326ed84aff081261cdac3cd46ace284c5dc62e90a952f
unchanged permissions never imply benign behavior
error: policy-denied: a `deny` policy refuses these changes until each is acknowledged; to accept one, run:
  wzi audit --acknowledge kit@1.1.0 inferred ef102849d5b497830d24ae027ff3199b4fa3a0d27e7f529a48c4946dbb82b126
```

The lock still names 1.0.0. The registry here is a directory; nothing is fetched over a network.
Delete `/tmp/wizzy-demo` and return to the root of the checkout.

A version that widened the public `uses` clause itself would need a new major version: `wzi publish`
refuses a smaller one with `mislabelled-version`.

**Fail.** The test runner can fail one host operation at a time and check what is left behind. In
`evals/package-interop/narrowed`:

```sh
wzi test --fault-matrix --simulation world.json
```

It runs the program's test once as usual, then in a simulated world once for each operation that can
fail, and exits with an error unless every run ends, finishes its cleanup and replays alike.
[The interop page](../evals/package-interop/README.md) names what the sweep does not reach: real
native libraries, two failures at once, and operations the tests do not use.

## 3. An algorithm suite

The [suite](../evals/leetcode/README.md) holds 130 LeetCode problems, each solved in Wizzy, Python, Go
and Rust with the same input and the same expected output. Test one, then run every Wizzy and Python driver:

```sh
wzi test evals/leetcode/problems/lc0004_median_of_two_sorted_arrays.wzi
python3 evals/leetcode/compare.py --wzi "$(command -v wzi)" --languages wzi py --runs 1
```

```text
running 5 tests
test leetcode examples ... ok
test empty and single element ... ok
test adversarial cuts at the ends and heavy duplicates ... ok
test every sorted pair over {0, 1, 2} up to length 4 matches brute force ... ok
test beyond the length limits: asymmetric arrays and partition checks ... ok

test result: ok. 5 passed; 0 failed
```

The second command prints a row for each problem and exits with an error if any output is wrong. The
heading and the last row of one run:

```text
problem                                       Wizzy lines  Wizzy ms  Python lines  Python ms
total                                                2831   15848.7          1658     2728.1
```

The milliseconds are one run on one machine and include starting each process. In that run the Python
programs finished sooner.

## 4. The compiler, written in Wizzy

There are two Wizzy compilers. Stage 0 is written in Rust, and `cargo install` gives you that one.
[`compiler/`](../compiler/) is written in Wizzy, and a release archive's `wzi` is that one, already
compiled. Either can check the source of the second:

```sh
wzi check compiler
```

```text
compiler: ok
```

Now run `compiler/` as an ordinary program. It has to be told where the standard library is. With a
release archive, that is the directory you extracted, the one that holds `bin` and `lib`:

```sh
toolchain=/path/to/the/extracted/archive
```

With a `wzi` built from source, stage it:

```sh
toolchain=/tmp/wizzy-toolchain
python3 - "$(command -v wzi)" <<'END'
import sys
from pathlib import Path
sys.path.insert(0, "scripts")
from toolchain import stage_library
stage_library(Path("/tmp/wizzy-toolchain/lib/wizzy"), Path(sys.argv[1]))
END
```

Then check a program with a hole in it twice, with your `wzi` and with `compiler/`:

```sh
wzi check examples/site/diagnostics/typed_hole.wzi
wzi run compiler -- --toolchain "$toolchain" check examples/site/diagnostics/typed_hole.wzi
```

Both print this:

```text
warning[hole]: `???` here is Int
 --> examples/site/diagnostics/typed_hole.wzi:6:21
6 |     let port: Int = ???
  |                     ^^^
  = help: ask what fits with `wzi query fits --file PATH --line LINE --column COLUMN`

examples/site/diagnostics/typed_hole.wzi: ok
```

The second takes ten to twenty seconds, because it compiles a whole compiler and runs it on the VM.
With a `wzi` built from source, the two answers come from two compilers. With an archive they come
from one compiler run two ways, so only a source build compares the two.

The compiler in `compiler/` handles a subset of programs that includes its own source. Rust code still
verifies its output, generates native code and links. [Reproducing the compiler](design/compiler-architecture.md#reproducing-the-compiler)
has the longer check, in which the compiler builds itself.

## Ask the compiler

A `???` in source is a *typed hole*: the program still checks, and the compiler says which type and
effects belong there and which names fit. Four saved sessions show the requests and the replies:

| Session | Command | Transcript |
| --- | --- | --- |
| What fits a typed hole | `wzi query fits` | [typed-hole.jsonl](transcripts/typed-hole.jsonl) |
| Queries about a program | `wzi serve` | [query.jsonl](transcripts/query.jsonl) |
| An editor session over the Language Server Protocol | `wzi lsp` | [lsp.jsonl](transcripts/lsp.jsonl) |
| A tool session over the Model Context Protocol | `wzi mcp` | [mcp.jsonl](transcripts/mcp.jsonl) |

A script wrote them, and it writes a session only when the Rust compiler and the compiler in
`compiler/` give the same replies. Each file
holds one JSON value per line: the command and the starting files, the messages sent, the replies, and
the exit status. `{dir}` stands for the session's own directory. These are examples, not release
evidence. From a checkout, with Python 3.13:

```sh
cargo build --release --locked -p wzi -p wizhost
python3 compiler/test_tool_frontends.py target/release/wzi --transcripts docs/transcripts
```

## What this does not show

These runs are on Linux. The authority checks are not an operating-system sandbox, a program that
takes no `Caps` is still ambient, and one host thread runs all tasks.
[STATUS.md](../STATUS.md#known-defects-and-limitations) lists the known defects and limits, and
[press and evidence](launch/press.md) links each claim to the test behind it.

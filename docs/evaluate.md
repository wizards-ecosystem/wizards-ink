# Evaluate Wizzy in ten minutes

Start a backend service, narrow a package's authority, run the algorithm suite and ask the
Wizzy compiler to check its own source. The source route needs no account.

## Get the compiler and examples

Use x86-64 Linux with Git, Python 3 and `curl`. Choose one installation path.

- **From source**, [build the toolchain](../site/src/content/docs/learn/installation.md#build-from-source).
  Return to the root of that same checkout after running the hello project.
- **From a release**, [verify and extract the archive](../site/src/content/docs/learn/release-archive.md#install)
  and add its `bin` directory to `PATH`. Get the examples at the matching tag, replacing
  `VERSION` with the version printed by `wzi --version`.

  ```sh
  git clone --depth 1 --branch vVERSION https://github.com/wizards-ecosystem/wizards-ink
  cd wizards-ink
  ```

Once `wzi --version` works, start the ten minutes. Run the commands from the checkout root
unless a step changes directory.

## How the parts connect

![Source goes through the query compiler, which infers effects and authority; package approval and the launch check that authority before the program runs on the VM or as native code, and tools ask the same compiler](assets/architecture.svg)

The compiler reads source once and answers every question from the same analysis. A function's
*effects* are the kinds of authority it can use, such as `fs.read`; the compiler infers them from
what the function calls and captures. A package install and a launch compare that computed
authority with what you allow, before any of the program runs.

## 1. A backend service

[http_service.wzi](../examples/v0.3/http_service.wzi) answers HTTP requests. Each request runs
under `supervise`, so a handler that fails ends its own request and not the service. The
handler reads `README.md` and calls its own `/health` route over a second connection. Start it
with the five kinds of authority it uses:

```sh
wzi run examples/v0.3/http_service.wzi --allow fs.read:. --allow io --allow secrets \
  --allow net.listen:127.0.0.1:8080 --allow net.connect:127.0.0.1:8080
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
$ wzi run examples/v0.3/http_service.wzi --allow fs.read:. --allow io --allow secrets --allow net.connect:127.0.0.1:8080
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
checkout=$PWD
demo=$(mktemp -d)
cd "$demo"
mkdir -p kit/src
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

The lock still names 1.0.0. To accept this change, run the `wzi audit --acknowledge` command
from your diagnostic inside `app`, then run `wzi update kit` there again. The update prints
`DENY (acknowledged)` and locks 1.1.0. Open `wzi.lock` to see the approval alongside the new
package version and tree hash.

The registry is a directory, so every step runs offline. Return to the checkout with
`cd "$checkout"`. You can now remove the temporary directory named by `$demo`.

A version that widened the public `uses` clause itself would need a new major version: `wzi publish`
refuses a smaller one with `mislabelled-version`.

**Fail.** The test runner can fail one host operation at a time and check what is left behind.
From the checkout root:

```sh
(cd evals/package-interop/narrowed && wzi test --fault-matrix --simulation world.json)
```

It runs the program's test once as usual, then in a simulated world once for each operation that can
fail, and exits with an error unless every run ends, finishes its cleanup and replays alike.
[The interop page](../evals/package-interop/README.md) describes the sweep in full.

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

The milliseconds are one run on one machine, include starting each process and time `wzi run`, which
executes on the VM. Add `wzi-native` to `--languages` to build and time standalone executables.

## 4. The compiler, written in Wizzy

Check the source of the [Wizzy compiler](../compiler/) with your installed compiler.

```sh
wzi check compiler
```

```text
compiler: ok
```

Now ask both your installed compiler and the compiler running from source to diagnose a
typed hole. Give the second command the installation directory so it can read the same
standard library.

```sh
toolchain=$(dirname "$(dirname "$(readlink -f "$(command -v wzi)")")")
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

The second command compiles the compiler and runs it on the VM. With the default source
installation, you just compared the Rust compiler (stage 0) with the Wizzy compiler. With an
archive, you compared the installed native Wizzy compiler with its source running on the VM.
Both use Rust for image verification, native code generation and linking.
[Reproducing the compiler](design/compiler-architecture.md#reproducing-the-compiler)
shows how to build successive generations and compare them byte for byte.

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
the exit status. `{dir}` stands for the session's own directory. To write them again from a checkout, with Python 3.13:

```sh
cargo build --release --locked -p wzi -p wizhost
python3 compiler/test_tool_frontends.py target/release/wzi --transcripts docs/transcripts
```

## Where to go next

[Your first project](../site/src/content/docs/learn/first-project.md) starts one of your own, and
[Writing Wizzy](wizzy.md) teaches the language on one page. [STATUS.md](../STATUS.md) lists every
capability with its evidence and the operating notes, and [press and evidence](launch/press.md) links
each claim to the test behind it.

The [coding comparison](../evals/agents/RESULTS.md) reports three rounds of eleven
tasks in Wizzy, Python, TypeScript, Go and Rust, with the tools, revisions, repairs
and losses retained beside the pass counts.

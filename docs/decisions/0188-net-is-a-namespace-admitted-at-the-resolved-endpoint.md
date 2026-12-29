# ADR-0188: `net` is a namespace admitted at the resolved endpoint

- Status: accepted
- Date: 2026-11-09
- Amended by: [ADR-0203](0203-eight-corrections-close-the-m2-audit.md),
  [ADR-0223](0223-eight-corrections-close-the-security-audit.md) (the IPv4-translated form and the local-use NAT64 prefix are classified),
  [ADR-0259](0259-a-private-name-grant-admits-its-resolved-addresses.md) (an explicit grant admits private results for one name)
- Extends: [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) (its ordering: `std.secrets`
  before `net`), [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (`net.Host` is a
  narrowed capability value), [ADR-0185](0185-a-host-wait-is-a-completion-the-driver-reports.md) (every
  socket wait is a host wait), and [ADR-0028](0028-stdlib-scope.md) (`std.http` is ordinary Wizzy over the
  minting core)
- Amends: [spec/13](../spec/13-effects.md) lines 14-23 (`net` becomes a namespace of two effects)

## Problem

`net` is named in three pages and defined in none.
[spec/13](../spec/13-effects.md) line 15 lists "`net` when `std.net` arrives", and
[design/effects.md](../design/effects.md) line 164 says "`std.net` does not exist". The only program
that uses it is a design sketch, [`examples/future/http_service.wzi`](../../examples/v0.3/http_service.wzi),
which declares `uses io, net` and writes `caps.net.listen(8080)`: the same field-read attenuation
ADR-0184 removes, and one effect for both a client and a server. A manifest that says only `net` cannot
tell a program that calls out from one that accepts connections, and the consumers that motivate this
row need exactly that difference.

Admission has a second problem that a host-name grant makes easy to get wrong. A grant such as `net:api.example.com`
names a host, but a connection goes to an address, and the name resolves to addresses the author did not
write. Deno's advisory
[GHSA-cpgj-f7g3-2pp2](https://github.com/denoland/deno/security/advisories/GHSA-cpgj-f7g3-2pp2)
(CVE-2026-49859, 2026-05-27) is this exact shape: the hostname was checked and the resolved addresses
were not, so a name whose answer was a loopback or private address reached an internal service. The
G-072 threat model records it as C11. A language that admits at the name repeats it.

## Program

[`examples/future/http_service.wzi`](../../examples/v0.3/http_service.wzi) is the sketch; it moves to
`examples/v0.3/http_service.wzi` with the decided spellings, and it serves `/greet` and `/health`:

```wzi no-parse
import std.http
import std.json

struct Greeting {
    name: String
    message: String
}

fn greet(req: http.Request) -> http.Response {
    let name = req.query("name").unwrap_or("stranger")
    http.ok(json.encode(Greeting(name: name, message: "Hello, {name}!")))
}

fn main(caps: Caps) uses io, net.listen {
    let listener = net.listen(caps, net.Bind(net.host(caps, "127.0.0.1").unwrap(), 8080)).unwrap()
    print("listening on :{net.local_port(listener)}")
    http.serve(listener, fn(req) {
        match req.path() {
            "/greet" => greet(req)
            "/health" => http.ok("up")
            _ => http.not_found()
        }
    })
}
```

A client narrows to one endpoint, rechecked on every redirect:

```wzi no-parse
fn fetch_report(caps: Caps) -> Result<String, http.Error> uses net.connect {
    let host = net.host(caps, "api.example.com").unwrap()
    let api = http.Endpoint(scheme: "http", host: host, port: 8080, path_prefix: "/v1/")
    http.get(api, "/v1/report")
}

fn retry_after(error: http.Error) -> Option<Int> {
    match error {
        RateLimited(retry_after_ms) => Some(retry_after_ms)
        _ => None
    }
}
```

## Decision

**`net` is a namespace with two members, `net.connect` and `net.listen`, and a connection is admitted
at the address it resolves to.** `uses net` rolls up both, as `fs` rolls up its two, and a manifest
tells a client from a server. The types are `net.Host` (a `Copy` capability: a name or literal address
with an optional port), and `net.Listener` and `net.Socket` (`opaque resource`s, `Transfer`, with a
built-in `close`), so a connection moves into its per-request task. The primitives are `net.host(caps,
name)` and `net.host(host, port)`, which are pure and **never resolve**; `net.connect(host, port) ->
Result<Socket, Error> uses net.connect` and `net.accept(listener)`, which park; `net.listen(caps,
Bind(host, port)) -> Result<Listener, Error> uses net.listen`; `net.local_port(l)`; `net.read(s, max)`;
`net.write(s, data) -> Int`, which returns the accepted count; `net.shutdown_write`; and `close` for both
resources, all under the completions of ADR-0185. **Admission:** at `connect`, the driver resolves the
host, admits each candidate address against the grant before any connect, and re-reads the peer address
after connecting. A grant spelled by name admits only addresses that are not loopback, link-local or
private, unless the grant was spelled with that literal address; the `exercised` audit event carries the
actual endpoint. Cancellation during resolve or connect is an abandoned completion. `std.http` is
ordinary Wizzy in `crates/wizc/src/standard/http.wzi`: HTTP/1.1 request and response with bounded
header bytes, `http.serve(listener, handler)` with one task per connection, and `http.get` and
`http.post_text` over a `net.Host`. `http.Endpoint` is a narrowing over `net.Host` holding scheme, host,
port and path prefix, and a redirect goes back through `net.host` and `net.connect`, so it is rechecked by
construction. `http.Error` is `RateLimited{retry_after_ms} | Timeout | Decode | Invalid | Denied`, an
attenuation shape and not an effect. **There is no TLS in M2**: `http.Endpoint` accepts scheme `http` only, and
`https` is `Invalid` until a record adds a TLS transport. A private peer on one machine is a loopback listener with a `std.secrets` token, which is the
authenticated half of a private channel; possession of an owned pipe ([ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md))
is the other half.

## Rejected

- **One `net` effect.** It is one fewer name, and it makes a manifest unable to say whether a program
  listens, which a reviewer must know before installing a service.
- **Resolve in `net.host` and admit the result.** The grant would then depend on a lookup done once,
  early, and a second answer at connect time (a rebinding) would not be checked. `net.host` stays pure and
  the driver checks every address at the moment of use.
- **Admit by name and trust the resolver.** This is the Deno advisory above, in this language.
- **Bundle a TLS crate for M2.** The license allow-list is closed on purpose
  ([ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md)), no M2 row names
  TLS, and Charter's HTTPS is post-M2 by its own gate. A half-built transport would be a claim without
  evidence.
- **Content-keyed recorded replies as a mechanism.** [ADR-0030](0030-deterministic-simulation.md)
  replays traces, and a recorded-response `net.Host` twin is an ordinary library on capability swapping,
  not a language feature.

## Interactions

- **Memory:** `Listener` and `Socket` are resources and follow the ordinary lifetime rules; a
  cancellation during resolve, connect or read closes the handle and leaks none.
- **Effects:** `net.connect` and `net.listen` are new effects, both rolled up by `net`. `STD_EFFECTS`
  gains them.
- **Authority:** a scoped grant is `net:<host>[:<port>]`, `net.connect:...` or `net.listen:<host>:<port>`
  ([ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md)). `wzi capabilities`
  distinguishes the two members.
- **Concurrency:** every wait is a host wait. `http.serve` spawns one task per connection and moves the
  `Socket` into it.
- **Tooling:** the simulation world scripts name-to-address answers and per-address accept, refuse and
  response, so the C11 fixture is deterministic and the fault matrix reaches connect, accept and read.
- **Native and component boundaries:** a component's network import is admitted by the same rule.
- **Self-hosting:** none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). `net` did not exist, so nothing
that ran changes; [`examples/future/http_service.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/examples/future/http_service.wzi) is promoted from a sketch. There is no epoch
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

## Acceptance

Task A5 of the M2 plan. `crates/wizc/tests/host_net.rs` covers a loopback listener on port 0 reporting
its port; a per-connection `Socket` moved into tasks; partial reads and writes; cancellation during
resolve, connect and read leaking no socket (the driver's handle count); the C11 fixture, where a name
whose second answer is loopback is `Denied` naming the address and a grant with the literal
`net:127.0.0.1:<port>` admits it; a redirect rechecked; `uses net` rolling up both members; and the fault
matrix reaching connect, accept and read faults. `crates/wzi/tests/cli.rs` covers `wzi capabilities`
telling a client from a server and `http_service.wzi` serving `/greet` and `/health` in the corpus. The
research gate is G-072's C11 on the evidence tag.

## Rationale

The resolved-address check is the fix the advisory itself shipped: check every resolved address after
resolution. The NDSS 2025 study of Deno's permissions ("Welcome to Jurassic Park") reports coarse
permissions as the root problem, which the two-member split and the endpoint narrowing answer.
`http.Endpoint`, the recheck on redirect, the rule against private networks and structured error kinds
with `retry_after_ms` come from the language research pass over Kujo's AI runtime, whose provider
client keeps an endpoint allowlist rechecked on redirect and returns typed errors a caller can branch
on. They are attenuation shapes over `net.Host`, so no new effect carries them. Deferring TLS keeps the
dependency list honest.

## Revisit if

A program needs to connect to a private address by name, such as an internal service discovered by DNS,
which would add an explicit grant form for it rather than weaken the default. Or TLS enters scope, which
reopens `http.Endpoint`'s `https` and a transport crate under an ADR-0141 amendment.

**Amended 2026-11-21.** An address in the IPv4-translated form `::ffff:0:a.b.c.d` is admitted by its IPv4 address's class, and the local-use NAT64 prefix `64:ff9b:1::/48` is internal as a whole ([ADR-0223](0223-eight-corrections-close-the-security-audit.md)).

**Amended 2026-12-22 (Rejected, the TLS crate).** The application named there is a planned one, and [ROADMAP.md](../../ROADMAP.md) now describes planned applications by what they need instead of by name. The decision is unchanged: that application's HTTPS comes after M2.

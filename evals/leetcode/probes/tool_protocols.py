# WZAUDIT: tooling. Drives `wzi serve`, `wzi mcp --root`, and `wzi lsp` over stdin from a file
# and prints every reply parsed, so a malformed frame or a died server is visible.
# Usage: py -3 tool_protocols.py <path to wzi.exe>
import json, os, pathlib, subprocess, sys, tempfile

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent.parent.parent
DEFAULT_WZI = REPO / "target" / "release" / ("wzi.exe" if os.name == "nt" else "wzi")
W = sys.argv[1] if len(sys.argv) > 1 else str(DEFAULT_WZI)
FILE = str(HERE / "tool_missing_uses.wzi")
TMP = pathlib.Path(tempfile.mkdtemp(prefix="wzaudit-protocols-"))


def run(args, payload: bytes):
    path = TMP / ("in-%d.bin" % len(list(TMP.iterdir())))
    path.write_bytes(payload)
    with path.open("rb") as stdin:
        r = subprocess.run([W, *args], stdin=stdin, capture_output=True)
    print("== wzi %s: exit %d, stderr %r" % (" ".join(args), r.returncode, r.stderr.decode(errors="replace")[:300]))
    return r.stdout


def lines(payload):
    return ("\n".join(json.dumps(m) for m in payload) + "\n").encode()


def show(o):
    print("   ", json.dumps(o)[:240])


# serve: one JSON object per line; the first stdout line is the catalogue banner.
out = run(["serve"], lines([
    {"id": "open", "method": "open", "params": {"file": FILE}},
    {"id": "diagnostics", "method": "diagnostics", "params": {}},
    {"id": "explain", "method": "explain", "params": {"code": "missing-effect"}},
    {"id": "nonsense", "method": "nonsense", "params": {}},
    {"nothing": True},
]) + b"not json at all\n")
for i, line in enumerate(out.decode("utf-8").splitlines()):
    if line.strip():
        o = json.loads(line)
        show({"banner": len(o.get("queries", []))} if i == 0 else o)

# mcp: JSON-RPC lines, legacy initialize handshake, confined to --root.
def rpc(i, m, p):
    return {"jsonrpc": "2.0", "id": i, "method": m, "params": p}

out = run(["mcp", "--root", str(HERE)], lines([
    rpc(1, "initialize", {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "wzaudit", "version": "1"}}),
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    rpc(2, "tools/list", {}),
    rpc(3, "tools/call", {"name": "open", "arguments": {"file": FILE}}),
    rpc(4, "tools/call", {"name": "diagnostics", "arguments": {}}),
    rpc(5, "tools/call", {"name": "open", "arguments": {"file": "../../../examples/v0.1/hello.wzi"}}),
    rpc(6, "tools/call", {"name": "no_such_tool", "arguments": {}}),
]))
for line in out.decode("utf-8").splitlines():
    if line.strip():
        o = json.loads(line)
        if o.get("id") == 2:
            o = {"id": 2, "tools": [t["name"] for t in o["result"]["tools"]]}
        show(o)

# lsp: Content-Length framed JSON-RPC.
uri = "file:///main.wzi"
prog = pathlib.Path(FILE).read_text(encoding="utf-8")
msgs = [
    rpc(1, "initialize", {"processId": None, "rootUri": None, "capabilities": {}}),
    {"jsonrpc": "2.0", "method": "initialized", "params": {}},
    {"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": uri, "languageId": "wizzy", "version": 1, "text": prog}}},
    rpc(2, "textDocument/hover", {"textDocument": {"uri": uri}, "position": {"line": 7, "character": 4}}),
    rpc(3, "textDocument/hover", {"textDocument": {"uri": uri}, "position": {"line": 99, "character": 99}}),
    rpc(4, "shutdown", None),
    {"jsonrpc": "2.0", "method": "exit", "params": None},
]
framed = b"".join(b"Content-Length: %d\r\n\r\n%s" % (len(b), b) for b in (json.dumps(m).encode() for m in msgs))
out = run(["lsp"], framed)
i = 0
while (at := out.find(b"\r\n\r\n", i)) >= 0:
    length = int(out[i:at].decode().split(":")[1])
    body = out[at + 4:at + 4 + length]
    i = at + 4 + length
    o = json.loads(body)
    if o.get("id") == 1:
        o = {"id": 1, "capabilities": sorted(o["result"]["capabilities"])}
    show(o)
print("lsp trailing bytes:", len(out) - i)

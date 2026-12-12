"""Exercise the Wizzy compiler's frontend entry points with a stage-0 launcher."""

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


COMPILER = Path(__file__).resolve().parent
REPOSITORY = COMPILER.parent
BOOTSTRAP = sys.argv[1] if len(sys.argv) == 2 else "wzi"


def encoded(value):
    return json.dumps(value, ensure_ascii=False).encode()


def request(method, params=None, identity=None, rpc=False):
    message = {"method": method}
    if params is not None:
        message["params"] = params
    if identity is not None:
        message["id"] = identity
    if rpc:
        message["jsonrpc"] = "2.0"
    return message


def frame(value):
    body = encoded(value)
    return f"Content-Length: {len(body)}\r\n\r\n".encode() + body


def frames(data):
    while data:
        header, body = data.split(b"\r\n\r\n", 1)
        length = int(header.removeprefix(b"Content-Length: "))
        yield json.loads(body[:length])
        data = body[length:]


def run(directory):
    standard = directory / "standard"
    shutil.copytree(REPOSITORY / "crates/wizc/src/standard", standard)
    for relative in ["wizc/src/prelude.wzi", "wizir/src/language.toml"]:
        shutil.copy(REPOSITORY / "crates" / relative, standard)

    def command(mode, *arguments):
        return [BOOTSTRAP, "run", "--", mode, "--standard-sources", standard, *arguments]

    def launched(mode, *arguments, stdin=b""):
        return subprocess.run(
            command(mode, *arguments), cwd=COMPILER, input=stdin,
            stdout=subprocess.PIPE, check=True, timeout=150,
        ).stdout

    work = directory / "work"
    source = work / "src"
    source.mkdir(parents=True)
    main = source / "main.wzi"
    terms = source / "terms.wzi"
    outside = directory / "outside.wzi"
    main.write_text(
        "import terms\n\nfn main() {\n    let number = terms.answer()\n    let _ = number\n}\n",
        encoding="utf-8",
    )
    terms.write_text(
        '/// The <strong>answer</strong>.\npub fn answer() -> Int { 42 }\n\nfn secret() {}\n',
        encoding="utf-8",
    )
    outside.write_text("fn main() {}\n", encoding="utf-8")
    position = {"file": str(main), "line": 4, "column": 12}
    shared_answer = {"type": "Int"}
    cli = launched("query", "typeAt", "--file", main, "--line", "5", "--column", "13")
    assert json.loads(cli) == shared_answer
    invalid = subprocess.run(
        command("query", "typeAt", "--file", main, "--line", "100", "--column", "1"),
        cwd=COMPILER, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150,
    )
    assert invalid.returncode == 1 and not invalid.stderr
    assert json.loads(invalid.stdout)["error"]["code"] == "query-failed"

    revised = "\n\nfn main() {\n    let number = true\n    let _ = number\n}\n"
    requests = [
        request("open", {"file": str(main), "root": str(work)}, 1),
        request("open", {"file": str(main)}, 1),
        request("typeAt", position, 2),
        request("symbols", position, "scope"),
        request("members", {"file": str(main), "line": 3, "column": 23}, "members"),
        request("definition", {"file": str(main), "line": 3, "column": 23}, 3),
        request("edit", {"file": str(main), "source": revised}, 4),
        request("typeAt", position, 5),
        request("open", {"file": str(main)}, 6),
        request(
            "edit",
            {"file": str(main), "source": "fn main() {\n    let value: Int = \n    let _ = value\n}\n"},
            7,
        ),
        request("expectedType", {"file": str(main), "line": 1, "column": 21}, 8),
        request("diagnostics", identity=9),
        request("shutdown", identity=10),
    ]
    data = b"{invalid\n" + b"\n".join(map(encoded, requests)) + b"\n"
    (
        banner, malformed, rejected, opened, typed, symbols, members, target, edited, changed,
        reopened, unfinished, expected, issues, shutdown,
    ) = [
        json.loads(line) for line in launched("serve", stdin=data).splitlines()
    ]
    assert any(query["name"] == "typeAt" for query in banner["queries"])
    assert malformed["id"] is None and not malformed["ok"]
    assert rejected["id"] == 1 and not rejected["ok"]
    assert opened["id"] == 1 and opened["result"]["files"] == [str(main), str(terms)]
    assert typed["result"] == shared_answer
    seed = subprocess.run(
        [BOOTSTRAP, "query", "symbols", "--file", main, "--line", "5", "--column", "13"],
        stdout=subprocess.PIPE, check=True, timeout=30,
    )
    binding = next(symbol for symbol in json.loads(seed.stdout) if symbol["name"] == "number")
    assert next(symbol for symbol in symbols["result"] if symbol["name"] == "number") == binding
    assert [symbol["name"] for symbol in members["result"]] == ["answer"]
    assert target["result"]["file"] == str(terms)
    assert edited["ok"] and changed["result"] == {"type": "Bool"}
    assert reopened["result"]["files"] == [str(main)]
    assert unfinished["ok"] and expected["result"] == {"expected_type": "Int"}
    assert all(issue["code"] != "hole" for issue in issues["result"])
    assert shutdown["ok"]

    html = launched("doc", terms).decode()
    assert "The &lt;strong&gt;answer&lt;/strong&gt;." in html
    assert "secret" not in html

    uri = "untitled:🌿"
    text = 'fn main() {\n    let x = 1\n    let _ = "🌿{x}"\n}\n'
    line = text.splitlines()[2]
    column = len(line[:line.index("x")].encode("utf-16-le")) // 2
    point = {"textDocument": {"uri": uri}, "position": {"line": 2, "character": column}}
    version_one = {"uri": uri, "version": 1}
    lsp_requests = [
        request("initialize", {"capabilities": {"general": {"positionEncodings": ["utf-16"]}}}, 1, True),
        request("initialized", {}, rpc=True),
        request("textDocument/didOpen", {"textDocument": {**version_one, "text": text}}, rpc=True),
        request("textDocument/definition", point, 2, True),
        request(
            "textDocument/didChange",
            {"textDocument": version_one, "contentChanges": [{"text": "unrelated"}]},
            rpc=True,
        ),
        request("textDocument/hover", point, 3, True),
        request("textDocument/completion", point, "complete", True),
        request("textDocument/didClose", {"textDocument": {"uri": uri}}, rpc=True),
        request("shutdown", identity=4, rpc=True),
        request("exit", rpc=True),
    ]
    data = b"Content-Length: 2\n\n{}" + b"".join(map(frame, lsp_requests))
    messages = list(frames(launched("lsp", stdin=data)))
    assert messages[0]["error"]["code"] == -32700
    lsp_replies = {reply["id"]: reply for reply in messages[1:] if "id" in reply}
    assert lsp_replies[1]["result"]["capabilities"]["positionEncoding"] == "utf-16"
    assert lsp_replies[2]["result"] == {
        "uri": uri, "range": {"start": {"line": 1, "character": 8}, "end": {"line": 1, "character": 9}},
    }
    assert "Int" in lsp_replies[3]["result"]["contents"]["value"]
    items = lsp_replies["complete"]["result"]["items"]
    assert any(item["label"] == "x" and item["detail"] == "Int" for item in items)
    assert lsp_replies[4]["result"] is None
    assert any(
        message.get("method") == "window/showMessage" and "stale" in message["params"]["message"]
        for message in messages
    )
    publications = [message for message in messages if message.get("method") == "textDocument/publishDiagnostics"]
    assert publications[-1]["params"] == {"uri": uri, "diagnostics": []}

    with subprocess.Popen(
        command("mcp", "--root", work), cwd=COMPILER,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    ) as mcp:
        def modern(method, parameters=None):
            meta = {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
            }
            message = request(method, {**(parameters or {}), "_meta": meta}, 1, True)
            mcp.stdin.write(encoded(message) + b"\n")
            mcp.stdin.flush()
            reply = json.loads(mcp.stdout.readline())
            assert reply["id"] == 1
            assert reply["result"]["resultType"] == "complete"
            return reply["result"]

        def call(name, arguments):
            return modern("tools/call", {"name": name, "arguments": arguments})

        try:
            assert modern("server/discover")["supportedVersions"] == ["2026-07-28"]
            schemas = {tool["name"]: tool["inputSchema"] for tool in modern("tools/list")["tools"]}
            assert schemas["open"]["oneOf"] == [{"required": ["file"]}, {"required": ["root"]}]
            assert "workspace" in schemas["typeAt"]["required"]
            assert call("open", {"file": str(outside)})["isError"]
            opened = call("open", {"file": "src/main.wzi"})["structuredContent"]
            handle = opened["workspace"]
            assert re.fullmatch(r"ws_[0-9a-f]{32}", handle)
            arguments = {"workspace": handle, **position}
            assert call("typeAt", arguments)["structuredContent"] == shared_answer
            assert call("closeWorkspace", {"workspace": handle})["structuredContent"] == {"closed": True}
            assert call("typeAt", arguments)["isError"]
        finally:
            mcp.stdin.close()
            assert mcp.wait(timeout=30) == 0

    legacy_requests = [
        request("tools/list", {}, 18446744073709551615, True),
        request(
            "initialize",
            {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "probe", "version": "1"}},
            1, True,
        ),
        request("notifications/initialized", {}, rpc=True),
        request("tools/call", {"name": "open", "arguments": {"file": "src/main.wzi"}}, 1, True),
        request("tools/call", {"name": "typeAt", "arguments": position}, 1, True),
    ]
    replies = [
        json.loads(line)
        for line in launched("mcp", "--root", work, stdin=b"\n".join(map(encoded, legacy_requests))).splitlines()
    ]
    assert len(replies) == 4
    assert replies[0]["id"] == 18446744073709551615 and "error" in replies[0]
    assert all(reply["id"] == 1 for reply in replies[1:])
    assert replies[1]["result"]["protocolVersion"] == "2025-11-25"
    assert replies[-1]["result"]["structuredContent"] == shared_answer


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="wzi-frontends-") as scratch:
        run(Path(scratch))
    print("Wizzy tool frontends passed")

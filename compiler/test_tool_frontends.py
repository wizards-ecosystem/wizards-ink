"""Exercise the Wizzy compiler's frontend entry points with a stage-0 launcher."""

import argparse
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path


COMPILER = Path(__file__).resolve().parent
REPOSITORY = COMPILER.parent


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


def authority_commands(command, launched, bootstrap, authority, effect_rows, manifest):
    standalone_effects = json.loads(launched("effects", authority, "--json"))
    assert standalone_effects == {"diagnostics": [], "effects": effect_rows}
    assert json.loads(launched("capabilities", authority, "--json")) == manifest

    packaged = authority.parent / "packaged"
    (packaged / "src").mkdir(parents=True)
    (packaged / "wzi.toml").write_text(
        '[package]\nname = "capabilities_fixture"\nversion = "1.0.0"\ntoolchain = "0.3.0"\n',
        encoding="utf-8",
    )
    (packaged / "src" / "main.wzi").write_text('fn main() { print("missing ceiling") }\n', encoding="utf-8")
    def package_report(binary):
        result = subprocess.run(
            [*binary, packaged, "--offline", "--json"], cwd=COMPILER,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150,
        )
        assert not result.stderr
        return result.returncode, json.loads(result.stdout)

    effect_status, checked = package_report(command("effects"))
    assert effect_status == 1 and checked["diagnostics"][0]["code"] == "missing-effect"
    assert checked["effects"][0]["inferred"] == ["io"]
    capability_status, report = package_report(command("capabilities"))
    assert capability_status == 0 and report["unsound"] is None
    assert report["dependencies"]["root"] == "capabilities_fixture"
    assert report["dependencies"]["pinned"] == "0.3.0"
    if bootstrap is not None:
        assert package_report([bootstrap, "effects"]) == (effect_status, checked)
        assert package_report([bootstrap, "capabilities"]) == (capability_status, report)

    source = authority.parent / "transition.wzi"
    replacement = authority.parent / "transition.txt"
    published = "pub fn chosen() uses io {}\n"
    proposed = 'pub fn chosen() uses io { print("new") }\n'
    source.write_text(published, encoding="utf-8")
    replacement.write_text(proposed, encoding="utf-8")
    selection = {"beforeLine": 0, "beforeColumn": 7, "afterLine": 0, "afterColumn": 7}
    params = {"file": str(source), "source": proposed, "expectedRevision": 0, **selection}
    transition = "authorityTransition"
    requests = [
        request("open", {"file": str(source)}, "open"),
        request(transition, params, "audit"),
        request(transition, {**params, "source": proposed.replace("chosen()", "chosen(_n: Int)")}, "header"),
        request(transition, {**params, "source": proposed.replace(" uses io", "")}, "invalid"),
        request(transition, {**params, "expectedRevision": 2**64 - 1}, "stale"),
        request(transition, {**params, "source": published}, "unpublished"),
    ]
    data = b"".join(encoded(row) + b"\n" for row in requests)
    rows = launched("serve", stdin=data).splitlines()
    results = {row["id"]: row for row in map(json.loads, rows[1:])}
    if bootstrap is not None:
        seed = subprocess.run(
            [bootstrap, "serve"], input=data, stdout=subprocess.PIPE, check=True, timeout=30,
        )
        expected = {row["id"]: row for row in map(json.loads, seed.stdout.splitlines()[1:])}
        assert results.keys() == expected.keys()
        for key, response in results.items():
            if key in ("open", "stale"):
                assert response == expected[key]
                continue
            reference = expected[key]["result"]
            assert reference["profile"]["limits"] and reference["profile"]["accounting_version"]
            # A full profile also requires work, storage and transport accounting.
            profile = response["result"]["profile"]
            assert profile is None or profile == reference["profile"]
            assert response == {**expected[key], "result": {**reference, "profile": profile}}
    audit = results["audit"]["result"]
    assert audit["assessed"] and audit["overall"] == "audit"
    assert audit["public_compatibility"] == "compatible"
    assert audit["exercise"] == {
        "complete": True, "change": "increased", "added": [{"module": "std", "file": None, "effect": "io"}],
        "removed": [],
    }
    assert audit["ceiling"] == {"complete": True, "change": "unchanged", "added": [], "removed": []}
    assert audit["source_pair"]["base_revision"] == 0
    header = results["header"]["result"]
    assert not header["assessed"] and header["reason"] == "changed non-authority declaration header or visibility"
    invalid = results["invalid"]["result"]
    assert invalid["after"]["outcome"] == "invalid" and invalid["after"]["inference_complete"]
    assert invalid["exercise"]["complete"] and not invalid["ceiling"]["complete"]
    assert results["stale"]["error"]["code"] == "compiler-invalidated"
    assert results["unpublished"]["result"]["overall"] == "noChange"
    assert source.read_text(encoding="utf-8") == published

    coordinates = ["--before-line", "1", "--before-column", "8", "--after-line", "1", "--after-column", "8"]
    cli = launched("authority-transition", source, replacement, *coordinates, "--json")
    assert json.loads(cli) == audit
    missing = subprocess.run(
        command("authority-transition", source, authority.parent / "missing.txt", *coordinates, "--json"),
        cwd=COMPILER, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150,
    )
    assert missing.returncode == 1 and not missing.stderr
    error = json.loads(missing.stdout)["error"]
    assert error["code"] == "cannot-read" and str(authority.parent / "missing.txt") in error["message"]


def public_interface(launched, bootstrap, workspace):
    source = workspace / "surface.wzi"
    source.write_text(
        "import std.time\n\n"
        "pub opaque struct Token<T: Ord> { secret: T }\n\n"
        "pub enum Mode {\n    Ready\n    Rated(points: Int)\n}\n\n"
        "pub interface Readable {\n    fn read(value: Self) -> Int\n}\n\n"
        "conform Mode to Readable {\n    fn read(value: Mode) -> Int {\n"
        "        let _ = value\n        1\n    }\n}\n\n"
        "pub effect cache.rebuild\n\n"
        "pub fn answer(number: Int = 5) -> Int uses io { number }\n\n"
        "pub fn choose(value: Int) -> Int { value }\n\n"
        "pub fn choose(value: Bool) -> Bool { value }\n\n"
        "fn argument() -> Int { 1 }\n\n"
        "fn observe() uses time {\n    let _ = choose(argument())\n    time.sleep_ms(1)\n}\n\n"
        "fn helper() {}\n",
        encoding="utf-8",
    )
    projected = json.loads(launched("query", "publicInterface", "--file", source))
    rows = {item["name"]: item for item in projected["items"]}
    assert rows["Token"]["kind"] == "opaque struct" and rows["Token"]["signature"] == "<T: Ord>"
    assert "helper" not in rows and rows["cache.rebuild"]["kind"] == "effect"
    assert rows["answer"]["uses"] == ["io"] and rows["answer"]["fip"]
    assert rows["answer"]["signature"] == "(number: Int = 5) -> Int"
    assert rows["surface.Mode to surface.Readable"]["kind"] == "conform"
    hashes = json.loads(launched("def-hash", source, "--json"))
    assert rows["Token"]["def_hash"] == next(row["def_hash"] for row in hashes if row["name"] == "Token")
    if bootstrap is not None:
        result = subprocess.run(
            [bootstrap, "interface", source, "--json"], stdout=subprocess.PIPE, check=True, timeout=30,
        )
        assert projected == json.loads(result.stdout)

    patch = workspace / "later" / source.name
    patch.parent.mkdir()
    patch.write_text(
        source.read_text(encoding="utf-8")
        .replace("uses io", "uses fs.read, io")
        .replace("choose(value: Int) -> Int", "choose(value: Int) -> Int uses io")
        .replace("fn argument() -> Int { 1 }", "fn argument() -> Bool { true }")
        .replace("fn helper() {}", 'fn helper() uses io { print("changed") }'),
        encoding="utf-8",
    )
    pair = {"base": str(source), "file": str(patch)}
    versions = {**pair, "previous": "1.2.3"}
    requests = [
        request("open", {"file": pair["base"]}, "base"),
        request("open", {"file": pair["file"]}, "patch"),
        request("interfaceDiff", pair, "diff"),
        request("diffCertificate", pair, "certificate"),
        request("versionCheck", {**versions, "proposed": "1.2.4"}, "refused"),
        request("versionCheck", {**versions, "proposed": "2.0.0"}, "accepted"),
    ]
    data = b"".join(encoded(row) + b"\n" for row in requests)

    def responses(raw):
        return {row["id"]: row for row in map(json.loads, raw.splitlines()[1:])}

    replies = responses(launched("serve", stdin=data))
    if bootstrap is not None:
        seed = subprocess.run(
            [bootstrap, "serve"], input=data, stdout=subprocess.PIPE, check=True, timeout=30,
        )
        assert replies == responses(seed.stdout)
    compared = replies["diff"]["result"]
    assert compared["verdict"] == "clause-breaking{effect}"
    assert [(change["name"], change["clause"], change["direction"]) for change in compared["changes"]] == [
        ("answer", "uses", "widened"),
        ("choose", "uses", "widened"),
    ]
    certificate = replies["certificate"]["result"]
    # Only the unchanged caller of the rebound overload can contribute time.
    assert certificate["bounded"] and certificate["effects"] == ["io", "time"]
    assert certificate["signatures_changed"] == 2
    assert replies["accepted"]["result"] == compared
    assert not replies["refused"]["ok"] and replies["refused"]["error"].startswith("error[mislabelled-version]")
    assert "a new major version (2.0.0)" in replies["refused"]["error"]
    assert certificate["sentence"] in replies["refused"]["error"]


def explanation_frontends(command, launched, standard, bootstrap):
    catalogue = (standard / "explanations.md").read_text(encoding="utf-8")
    explanations = dict(section.split("\n\n", 1) for section in catalogue[2:-1].split("\n\n# "))
    absent = "unlisted-fixture-explanation"
    requests = [request("explained", identity="list")]
    requests.extend(request("explain", {"code": code}, code) for code in explanations)
    requests.append(request("explain", {"code": absent}, absent))
    replies = {
        reply["id"]: reply["result"]
        for reply in map(
            json.loads,
            launched("serve", stdin=b"".join(encoded(row) + b"\n" for row in requests)).splitlines()[1:],
        )
    }
    assert replies["list"] == sorted(explanations)
    for code, text in explanations.items():
        assert replies[code] == {"code": code, "explanation": text}
    assert replies[absent] == {"code": absent, "explanation": None}
    assert json.loads(launched("query", "explain", "--code", "missing-effect")) == replies["missing-effect"]
    listed = launched("explain", "--list", "--json")
    assert json.loads(listed) == replies["list"]
    known = launched("explain", "missing-effect")
    assert known.decode() == f"missing-effect\n\n{explanations['missing-effect']}\n"
    failure = subprocess.run(
        command("explain", absent, "--json"), cwd=COMPILER,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150,
    )
    assert failure.returncode == 1 and not failure.stderr
    assert json.loads(failure.stdout) == replies[absent]
    if bootstrap is not None:
        for args, status, stdout in [
            (("--list", "--json"), 0, listed),
            (("missing-effect",), 0, known),
            ((absent, "--json"), 1, failure.stdout),
        ]:
            seed = subprocess.run(
                [bootstrap, "explain", *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30,
            )
            assert (seed.returncode, seed.stdout, seed.stderr) == (status, stdout, b"")
    return replies["missing-effect"], replies["list"]


def sarif_frontends(launcher, launched, standard, workspace, bootstrap):
    project = workspace / "SARIF café #"
    (project / "src").mkdir(parents=True)
    main = project / "src" / "main.wzi"
    first = 'fn main() { print("proof") }'
    last = 'fn sample() -> (String, Int) { ("🌿", ???) }'
    source = f"{first}\r\n\r\n{last}\r\n".encode()
    main.write_bytes(source)
    requests = [
        request("sarif", identity="absent"),
        request("open", {"file": str(main)}, "open"),
        request("sarif", identity="report"),
    ]
    replies = {
        row["id"]: row
        for row in map(
            json.loads,
            launched("serve", stdin=b"".join(encoded(item) + b"\n" for item in requests)).splitlines()[1:],
        )
    }
    assert not replies["absent"]["ok"]
    report = replies["report"]["result"]
    assert report == json.loads(launched("query", "sarif", "--file", main))
    run = report["runs"][0]
    assert "invocations" not in run
    assert [rule["id"] for rule in run["tool"]["driver"]["rules"]] == ["missing-effect", "hole"]
    effect, hole = run["results"]
    location = hole["locations"][0]["physicalLocation"]
    assert location["artifactLocation"]["uri"] == main.as_uri()
    assert location["region"] == {
        "startLine": 3, "endLine": 3,
        "startColumn": last.index("???") + 1, "endColumn": last.index("???") + 4,
    }
    replacement = effect["fixes"][0]["artifactChanges"][0]["replacements"][0]
    assert replacement["insertedContent"]["text"] == " uses io"
    assert replacement["deletedRegion"] == {
        "startLine": 1, "endLine": 1, "startColumn": 10, "endColumn": 10,
    }
    assert hole["level"] == "warning" and hole["fixes"] == []

    checked = subprocess.run(
        [*launcher, "project-check", project, standard, "0.3.0", "2026", "--format=sarif"],
        cwd=COMPILER, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150,
    )
    assert (checked.returncode, checked.stderr, json.loads(checked.stdout)) == (1, b"", report)
    if bootstrap is not None:
        seed = subprocess.run(
            [bootstrap, "check", main, "--format", "sarif"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30,
        )
        assert (seed.returncode, seed.stdout, seed.stderr) == (1, checked.stdout, b"")

    unreadable = subprocess.run(
        [*launcher, "check", standard, "--format", "sarif"], cwd=COMPILER, input=b"\xff",
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150,
    )
    assert unreadable.returncode == 1 and not unreadable.stderr
    failure = json.loads(unreadable.stdout)["runs"][0]
    assert failure["results"] == []
    invocation = failure["invocations"][0]
    assert invocation["executionSuccessful"] is False
    assert invocation["toolExecutionNotifications"][0]["descriptor"]["id"] == "cannot-read"

    empty = workspace / "empty SARIF project"
    empty.mkdir()
    no_sources = subprocess.run(
        [*launcher, "project-check", empty, standard, "0.3.0", "2026", "--format", "sarif"],
        cwd=COMPILER, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150,
    )
    assert no_sources.returncode == 1 and not no_sources.stderr
    invocation = json.loads(no_sources.stdout)["runs"][0]["invocations"][0]
    assert invocation["executionSuccessful"] is False
    assert invocation["toolExecutionNotifications"][0]["descriptor"]["id"] == "no-sources"


def rename_frontends(command, launched, bootstrap, directory):
    work = directory / "rename"
    source = work / "src"
    source.mkdir(parents=True)
    main = source / "main.wzi"
    terms = source / "terms.wzi"
    mirror = source / "mirror.wzi"
    main_text = 'import terms\n\nfn main() {\n    let value = terms.answer(ready: 1)\n    let _ = value\n}\n'
    terms_text = """pub fn answer(ready: Int) -> Int { ready }

pub fn limit() -> Int { 0 }

struct Record {
    label: Int
}

fn record() -> Int {
    let label = 1
    let made = Record(label)
    {
        let Record(label) = made
        label
    }
}

fn capture() -> Int {
    let outside = 1
    {
        let candidate = 2
        outside + candidate
    }
}

pub effect cache.read
pub effect cache.write
"""
    main.write_text(main_text, encoding="utf-8")
    terms.write_text(terms_text, encoding="utf-8")
    mirror.write_text(terms_text, encoding="utf-8")
    position = {"file": str(main), "line": 3, "column": 23}

    def proposed(texts, change):
        for group in change["edits"]:
            path = Path(group["file"])
            current = texts[path].encode()
            for edit in reversed(group["edits"]):
                span = edit["span"]
                current = current[:span["start"]] + edit["replacement"].encode() + current[span["end"]:]
            texts[path] = current.decode()
        return texts

    def query(position, name, identity):
        return request("rename", {**position, "new_name": name}, identity)

    alias = {**position, "column": 17}
    module = {**position, "line": 0, "column": 8}
    parameter = {**position, "column": 30}

    def declaration(line, column=8):
        return {"file": str(terms), "line": line, "column": column}

    overlaid = '/// Revising 🌿\n' + main_text
    requests = [
        request("open", {"file": str(main)}, "file"),
        query(position, "fetch", "incomplete"),
        request("open", {"root": str(work)}, "project"),
        query(position, "fetch", "function"),
        query(parameter, "prepared", "parameter"),
        query(alias, "other", "alias"),
        query(module, "items", "module"),
        query(declaration(5), "title", "field"),
        query(declaration(9), "changed", "local"),
        query(declaration(18), "candidate", "capture"),
        query(declaration(25, 12), "storage", "effect"),
        query(position, "limit", "collision"),
        query(position, "CamelCase", "invalid"),
        request("edit", {"file": str(main), "source": overlaid}, "edit"),
        query({**position, "line": 4}, "fetch", "unsaved"),
        request("shutdown", identity="shutdown"),
    ]
    data = b"\n".join(map(encoded, requests)) + b"\n"
    banner, *messages = map(json.loads, launched("serve", stdin=data).splitlines())
    assert any(item["name"] == "rename" for item in banner["queries"])
    replies = {message["id"]: message for message in messages}
    for identity, code in [
        ("incomplete", "incomplete-project"),
        ("collision", "rename-collision"),
        ("capture", "rename-collision"),
        ("invalid", "invalid-rename"),
    ]:
        assert not replies[identity]["ok"]
        assert replies[identity]["error"].startswith(code + ":")
    sources = {main: main_text, terms: terms_text}
    expected = {
        "function": {path: text.replace("answer", "fetch") for path, text in sources.items()},
        "parameter": {path: text.replace("ready", "prepared") for path, text in sources.items()},
        "alias": {**sources, main: main_text.replace("import terms", "import terms as other").replace("terms.", "other.")},
        "module": {**sources, main: main_text.replace("terms", "items")},
        "field": {**sources, terms: terms_text.replace("label: Int", "title: Int").replace("Record(label)", "Record(title: label)")},
        "local": {**sources, terms: terms_text.replace("let label = 1", "let changed = 1").replace("let made = Record(label)", "let made = Record(label: changed)")},
        "effect": {**sources, terms: terms_text.replace("effect cache", "effect storage")},
    }
    for identity, texts in expected.items():
        change = replies[identity]["result"]
        assert proposed(sources.copy(), change) == texts
        assert {group["revision"] for group in change["edits"]} == {0}
        assert change["renames"] == (
            [{"old_file": str(terms), "new_file": str(source / "items.wzi"), "revision": 0}]
            if identity == "module" else []
        )
    unsaved = replies["unsaved"]["result"]
    assert {Path(group["file"]).name: group["revision"] for group in unsaved["edits"]} == {"main.wzi": 1, "terms.wzi": 0}
    assert proposed({**sources, main: overlaid}, unsaved)[main] == overlaid.replace("answer", "fetch")

    cli = launched(
        "query", "rename", "--root", work, "--file", main, "--line", "4",
        "--column", "24", "--new-name", "fetch", "--json",
    )
    assert json.loads(cli) == replies["function"]["result"]

    def lsp(capabilities, executable=None, check_freshness=False):
        selected = {"textDocument": {"uri": main.as_uri()}, "position": {"line": 4, "character": 23}, "newName": "fetch"}
        move = {**selected, "position": {"line": 1, "character": 8}, "newName": "items"}
        messages = [
            request("initialize", {"rootUri": work.as_uri(), "capabilities": capabilities}, "init", True),
            request("initialized", {}, rpc=True),
            request("textDocument/didOpen", {
                "textDocument": {"uri": main.as_uri(), "languageId": "wizzy", "version": 9, "text": overlaid},
            }, rpc=True),
            request("textDocument/rename", selected, "function", True),
            request("textDocument/rename", move, "module", True),
            request("shutdown", {}, "shutdown", True),
            request("exit", rpc=True),
        ]
        if check_freshness:
            return verify_freshness(messages, selected)
        data = b"".join(map(frame, messages))
        if executable is None:
            output = launched("lsp", stdin=data)
        else:
            output = subprocess.run([executable, "lsp"], input=data, stdout=subprocess.PIPE, check=True, timeout=30).stdout
        return {message["id"]: message for message in frames(output) if "id" in message}

    def verify_freshness(messages, selected):
        replies = {}

        def read_until(stream, identity):
            while identity not in replies:
                header = stream.readline()
                assert header.startswith(b"Content-Length: "), header
                count = int(header.split(b":", 1)[1])
                assert stream.readline() == b"\r\n"
                message = json.loads(stream.read(count))
                if "id" in message:
                    replies[message["id"]] = message
            return replies[identity]

        def write_requests(stream, requests):
            stream.write(b"".join(map(frame, requests)))
            stream.flush()

        def refused(process, identity, code):
            write_requests(process.stdin, [request("textDocument/rename", selected, identity, True)])
            error = read_until(process.stdout, identity)["error"]
            assert error["code"] == -32602
            assert error["message"].startswith(code + ":")

        with subprocess.Popen(command("lsp"), cwd=COMPILER, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
            write_requests(process.stdin, messages[:-2])
            read_until(process.stdout, "module")
            terms.write_text(terms_text.replace("Int { 0 }", "Int { 9 }"), encoding="utf-8")
            refused(process, "stale", "rename-source-changed")
            terms.write_text(terms_text, encoding="utf-8")

            reverse = source / "reverse.wzi"
            reverse.write_text("import terms\nfn reverse() -> Int { terms.answer(ready: 6) }\n", encoding="utf-8")
            refused(process, "reverse", "rename-source-changed")
            reverse.unlink()

            mirror.unlink()
            mirror.hardlink_to(terms)
            refused(process, "hardlink", "rename-source-alias")
            mirror.unlink()
            mirror.write_text(terms_text, encoding="utf-8")

            terms.unlink()
            terms.symlink_to(mirror.name)
            refused(process, "symlink", "rename-source-alias")
            terms.unlink()
            terms.write_text(terms_text, encoding="utf-8")

            write_requests(process.stdin, [request("textDocument/rename", selected, "restored", True)])
            assert read_until(process.stdout, "restored")["result"] == replies["function"]["result"]
            write_requests(process.stdin, messages[-2:])
            read_until(process.stdout, "shutdown")
            assert process.wait(timeout=30) == 0
        return replies

    document_changes = {"workspace": {"workspaceEdit": {"documentChanges": True, "resourceOperations": ["rename"]}}}
    supported = lsp(document_changes, check_freshness=True)
    assert supported["init"]["result"]["capabilities"]["renameProvider"] is True
    edits = supported["function"]["result"]["documentChanges"]
    assert [edit["textDocument"] for edit in edits] == [
        {"uri": main.as_uri(), "version": 9}, {"uri": terms.as_uri(), "version": None},
    ]
    assert edits[0]["edits"] == [{
        "range": {"start": {"line": 4, "character": 22}, "end": {"line": 4, "character": 28}},
        "newText": "fetch",
    }]
    assert supported["module"]["result"]["documentChanges"][-1] == {
        "kind": "rename", "oldUri": terms.as_uri(), "newUri": (source / "items.wzi").as_uri(),
    }
    baseline = lsp({})
    assert baseline["function"]["result"]["changes"][main.as_uri()] == edits[0]["edits"]
    assert baseline["module"]["error"]["code"] == -32602
    if bootstrap is not None:
        seed = lsp(document_changes, bootstrap)
        for identity in ["function", "module"]:
            assert supported[identity]["result"] == seed[identity]["result"]
    assert main.read_text(encoding="utf-8") == main_text
    assert terms.read_text(encoding="utf-8") == terms_text
    assert mirror.read_text(encoding="utf-8") == terms_text
    assert not (source / "items.wzi").exists()


def source_admission(bootstrap, directory):
    if bootstrap is None:
        return
    fixture = directory / "source-admission"
    fixture.mkdir()
    shutil.copy(COMPILER / "src" / "query_accounting.wzi", fixture)
    probe = fixture / "probe.wzi"
    probe.write_text(
        '''import query_accounting

test "a query admits each UTF-8 source version once and latches the first refusal" {
    let limits = query_accounting.Limits(source_bytes: 4, operation_source_bytes: 6, diagnostics: 2)
    var first = query_accounting.new(limits)
    assert query_accounting.admit(&first, "source.wzi", "é") == Ok(())
    assert query_accounting.admit(&first, "source.wzi", "é") == Ok(())
    assert query_accounting.admit(&first, "source.wzi", "🦊") == Ok(())
    assert first.operation_source_bytes == 6
    let refused = query_accounting.admit(&first, "another.wzi", "é")
    assert refused == Err("compiler-budget-exceeded: compiler operation exceeded its declared resource limits: the `operation_source_bytes` limit is 6")
    assert first.operation_source_bytes == 6
    assert query_accounting.admit(&first, "source.wzi", "é") == refused

    var retry = query_accounting.new(limits)
    assert query_accounting.admit(&retry, "another.wzi", "é") == Ok(())
    assert retry.operation_source_bytes == 2
    assert query_accounting.admit(&retry, "another.wzi", "ééé") == Err("compiler-program-limit: the program exceeds the declared `source_bytes` limit of 4: change the program")

    var answer = query_accounting.new(limits)
    assert query_accounting.diagnostics(&answer, 2) == Ok(())
    assert query_accounting.diagnostics(&answer, 2) == Ok(())
    let overflow = query_accounting.diagnostics(&answer, 3)
    assert overflow == Err("compiler-answer-limit: the answer exceeds the declared `diagnostics` limit of 2: ask for less or declare a higher limit")
    assert query_accounting.diagnostics(&answer, 0) == overflow
}
''',
        encoding="utf-8",
    )
    subprocess.run([bootstrap, "test", probe], check=True, timeout=30)


def lsp_lifecycle(launched, bootstrap):
    uri = "untitled:wizzy-lifecycle"
    open_document = {
        "textDocument": {
            "uri": uri, "languageId": "wizzy", "version": 1,
            "text": "fn main() {}\n",
        },
    }
    messages = [
        request("textDocument/hover", identity="before", rpc=True),
        request("initialize", identity="init", rpc=True),
        request("textDocument/hover", identity="waiting", rpc=True),
        request("textDocument/didOpen", open_document, rpc=True),
        request("initialized", [], rpc=True),
        request("textDocument/hover", identity="still-waiting", rpc=True),
        {"jsonrpc": "2.0", "id": "response", "result": None},
        request("initialized", rpc=True),
        request("textDocument/didOpen", open_document, rpc=True),
        request("textDocument/hover", identity=2**31, rpc=True),
        request("extension/probe", [], identity=-(2**31), rpc=True),
        request("textDocument/hover", [], identity="array", rpc=True),
        {**request("extension/null", identity="null-params", rpc=True), "params": None},
        request("textDocument/didClose", False, identity="notification-id", rpc=True),
        request("textDocument/didClose", False, rpc=True),
        {"method": "textDocument/didClose"},
        request("shutdown", identity="end", rpc=True),
        request("textDocument/hover", identity="after", rpc=True),
        request("exit", rpc=True),
    ]
    data = b"".join(map(frame, messages))
    replies = list(frames(launched("lsp", stdin=data)))
    errors = [(reply["id"], reply["error"]["code"]) for reply in replies if "error" in reply]
    assert errors == [
        ("before", -32002), ("waiting", -32002), ("still-waiting", -32002),
        (None, -32600), (-(2**31), -32601), ("array", -32602),
        ("null-params", -32601), ("notification-id", -32600), (None, -32600),
        ("after", -32600),
    ]
    publications = [
        reply["params"] for reply in replies
        if reply.get("method") == "textDocument/publishDiagnostics"
    ]
    assert publications == [{"uri": uri, "version": 1, "diagnostics": []}]
    assert replies[-2] == {"jsonrpc": "2.0", "id": "end", "result": None}
    if bootstrap is not None:
        seed = subprocess.run(
            [bootstrap, "lsp"], input=data, stdout=subprocess.PIPE, check=True, timeout=30,
        )
        assert replies == list(frames(seed.stdout))


def create_project(directory, bootstrap, compiler):
    host = Path(bootstrap).with_name("wizfiles" + Path(bootstrap).suffix)
    env = {**os.environ, "WZI_FILES_HOST": str(host.resolve())}
    actual, reference = directory / "actual", directory / "reference"
    actual.mkdir()
    reference.mkdir()

    def files(root):
        return {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}

    def create(executable, cwd, name):
        return subprocess.run([executable, "new", name], cwd=cwd, env=env, capture_output=True, timeout=120)

    expected = create(bootstrap, reference, "project_one")
    made = create(compiler, actual, "project_one")
    assert expected.returncode == made.returncode == 0, (expected.stderr, made.stderr)
    assert made.stdout == expected.stdout and made.stderr == expected.stderr
    snapshot = files(reference)
    assert snapshot and files(actual) == snapshot
    for name in ("project_one", "std", "if", "2bad", "bad-name"):
        refused = create(compiler, actual, name)
        assert refused.returncode != 0 and files(actual) == snapshot, (name, refused.stderr)
    partial = actual / "partial"
    request = {"version": 1, "scaffold": {"root": str(partial), "files": [
        {"path": "first", "source": "ok"}, {"path": "../escape", "source": "refused"},
    ]}}
    failed = subprocess.run([host], input=encoded(request), capture_output=True, timeout=30)
    assert failed.returncode != 0 and not partial.exists() and files(actual) == snapshot


def run(directory, bootstrap, compiler):
    if compiler is not None and bootstrap is not None:
        create_project(directory, bootstrap, compiler)
    standard = directory / "standard"
    shutil.copytree(REPOSITORY / "crates/wizc/src/standard", standard)
    for relative in ["wizc/src/prelude.wzi", "wizir/src/language.toml"]:
        shutil.copy(REPOSITORY / "crates" / relative, standard)
    source_admission(bootstrap, directory)

    launcher = [compiler] if compiler is not None else [bootstrap, "run", "--"]

    def command(mode, *arguments):
        return [*launcher, mode, "--standard-sources", standard, *arguments]

    def reference(question, file, line, column):
        if bootstrap is None:
            return None
        result = subprocess.run(
            [bootstrap, "query", question, "--file", file, "--line", str(line), "--column", str(column)],
            stdout=subprocess.PIPE, check=True, timeout=30,
        )
        return json.loads(result.stdout)

    def launched(mode, *arguments, stdin=b""):
        return subprocess.run(
            command(mode, *arguments), cwd=COMPILER, input=stdin,
            stdout=subprocess.PIPE, check=True, timeout=150,
        ).stdout

    lsp_lifecycle(launched, bootstrap)
    explanation, explained = explanation_frontends(command, launched, standard, bootstrap)
    rename_frontends(command, launched, bootstrap, directory)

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

    gaps = work / "gaps.wzi"
    gap_text = (
        "fn make() -> Int { 1 }\n\nfn pick(ready: Int) -> Int {\n"
        "    let selected: Int = ???\n    let _ = ready\n    selected\n}\n"
    )
    gaps.write_text(gap_text, encoding="utf-8")
    prefix_source = "fn main() {\n    let _ = 1 +"
    candidate = directory / "candidate.wzi"
    invalid_name = directory / "candidate_1.wzi"
    for path in (candidate, invalid_name):
        path.write_text(prefix_source, encoding="utf-8")
    cursor = {"line": 1, "column": len(prefix_source.splitlines()[1]), "expectedRevision": 0}
    gap_position = {"file": str(gaps), "line": 3, "column": 25}
    revised = "\n\nfn main() {\n    let number = true\n    let _ = number\n}\n"
    requests = [
        request("open", {"file": str(main), "root": str(work)}, 1),
        request("open", {"file": str(main)}, 1),
        request("defHash", {"file": str(main)}, "hashes"),
        request(
            "edit",
            {"file": str(terms), "source": terms.read_text().replace("answer() -> Int { 42 }", "answer( ) -> Int {42}")},
            "reformat",
        ),
        request("defHash", {"file": str(main)}, "reformatted-hashes"),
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
        request("open", {"file": str(gaps)}, "open-gaps"),
        request("holes", identity="holes"),
        request("fits", gap_position, "fits"),
        request("contextFor", gap_position, "before"),
        request("edit", {"file": str(gaps), "source": gap_text.replace("{ 1 }", "{ 2 }")}, "change-gaps"),
        request("contextFor", gap_position, "after"),
        request("open", {"file": str(candidate)}, "open-prefix"),
        request("prefixTypability", dict(cursor, file=str(candidate)), "possible"),
        request("prefixTypability", dict(cursor, file=str(candidate), expectedRevision=1), "stale"),
        request("open", {"file": str(invalid_name)}, "open-invalid"),
        request("prefixTypability", dict(cursor, file=str(invalid_name)), "invalid"),
        request("shutdown", identity=10),
    ]
    data = b"{invalid\n" + b"\n".join(map(encoded, requests)) + b"\n"
    (
        banner, malformed, rejected, opened, hashes, _, reformatted, typed, symbols, members, target, edited, changed,
        reopened, unfinished, expected, issues, _, holes, fits, before, _, after,
        _, possible, stale, _, invalid_prefix, shutdown,
    ) = [
        json.loads(line) for line in launched("serve", stdin=data).splitlines()
    ]
    assert any(query["name"] == "typeAt" for query in banner["queries"])
    assert malformed["id"] is None and not malformed["ok"]
    assert rejected["id"] == 1 and not rejected["ok"]
    assert opened["id"] == 1 and opened["result"]["files"] == [str(main), str(terms)]
    assert hashes["result"] == reformatted["result"]
    cli_hashes = json.loads(launched("def-hash", main, "--json"))
    assert cli_hashes == hashes["result"]
    if bootstrap is not None:
        seed = subprocess.run(
            [bootstrap, "def-hash", main, "--json"], stdout=subprocess.PIPE,
            check=True, timeout=30,
        )
        assert json.loads(seed.stdout) == cli_hashes
    assert typed["result"] == shared_answer
    binding = next(symbol for symbol in symbols["result"] if symbol["name"] == "number")
    assert binding["ty"] == "Int" and binding["kind"] == "binding" and not binding["assignable"]
    seed = reference("symbols", main, 5, 13)
    if seed is not None:
        assert binding == next(symbol for symbol in seed if symbol["name"] == "number")
    assert [symbol["name"] for symbol in members["result"]] == ["answer"]
    assert target["result"]["file"] == str(terms)
    assert edited["ok"] and changed["result"] == {"type": "Bool"}
    assert reopened["result"]["files"] == [str(main)]
    assert unfinished["ok"] and expected["result"] == {"expected_type": "Int"}
    assert all(issue["code"] != "hole" for issue in issues["result"])
    assert shutdown["ok"]
    assert stale["error"]["code"] == "compiler-invalidated"
    assert possible["result"]["verdict"] == "possible"
    assert invalid_prefix["result"]["verdict"] == "unknown"
    assert invalid_prefix["result"]["witness"] is None
    if bootstrap is not None:
        candidate.write_text(prefix_source + possible["result"]["witness"], encoding="utf-8")
        subprocess.run([bootstrap, "check", candidate, "--deny-warnings"], check=True, timeout=30)
    assert holes["result"][0]["at"] == fits["result"]["at"]
    choices = [fit["text"] for fit in fits["result"]["fits"]]
    context = reference("contextFor", gaps, 4, 26)
    if context is not None:
        assert choices == [fit["text"] for fit in context["fits"]]
        assert before["result"]["enclosing"] == context["enclosing"]
        assert before["result"]["related"] == context["related"]
    assert choices[:2] == ["ready", "make()"]
    assert before["result"]["enclosing"]["what"] == "fn pick"
    assert "fn make" in [definition["what"] for definition in before["result"]["related"]]
    assert before["result"]["revision"] == 0 and after["result"]["revision"] == 1

    authority = work / "authority.wzi"
    authority.write_text(
        "fn invoke(work: fn() -> Int) -> Int { work() }\n\n"
        "fn answer() -> Int { 42 }\n\n"
        "fn defaulted(items: List<Int> = [1]) -> Int { items.len() }\n\n"
        "fn with_default() -> Int { defaulted() }\n\n"
        'pub fn emit() uses io { print("hello") }\n\n'
        "fn main() uses io {\n    let _ = invoke(work: answer)\n    emit()\n}\n\n"
        'test "effect" { print("test") }\n',
        encoding="utf-8",
    )
    authority_requests = [
        request("open", {"file": str(authority)}, "open-authority"),
        request("effects", identity="effect-rows"),
        request("capabilities", {"file": str(authority)}, "authority"),
    ]
    authority_replies = {
        reply["id"]: reply["result"]
        for reply in map(json.loads, launched("serve", stdin=b"\n".join(map(encoded, authority_requests)) + b"\n").splitlines()[1:])
    }
    effects = {row["function"]: row for row in authority_replies["effect-rows"]}
    assert effects["answer"]["fip"] and effects["defaulted"]["fip"]
    assert not effects["with_default"]["fip"] and not effects["invoke"]["fip"]
    assert effects["invoke"]["forwards"] == ["work"]
    assert effects["emit"]["inferred"] == ["io"] and effects["emit"]["behavior"] == ["state"]
    assert effects["emit"]["origins"] == [{"module": "std", "effect": "io", "provenance": "ambient"}]
    manifest = authority_replies["authority"]
    assert manifest["unsound"] is None and not manifest["full_authority"]
    assert manifest["program"]["inferred"][0]["reached_by"] == ["authority.emit"]
    assert manifest["tests"]["inferred"][0]["reached_by"] == ['test "effect"']
    if bootstrap is not None:
        for command_name, key in [("effects", "effect-rows"), ("capabilities", "authority")]:
            result = subprocess.run(
                [bootstrap, command_name, authority, "--json"],
                stdout=subprocess.PIPE, check=True, timeout=30,
            )
            seed = json.loads(result.stdout)
            if command_name == "effects":
                seed = seed["effects"]
            assert authority_replies[key] == seed

    # The compiler can name a foreign function through stored data without invoking it here.
    reach = work / "reach.wzi"
    reach.write_text(
        """pub enum ClockError {
    Failed(Int64)
}

pub fn from_code(code: Int64) -> ClockError { ClockError.Failed(code) }

binding clock from "libclock" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error ClockError

    fn ticks() -> Int64
        symbol "clock_ticks"
        returns value
        callbacks none
        reentrancy none
}

fn read_clock() -> Int64 { clock.ticks() }
let held = read_clock
let fetch = held

fn indirect() -> Int64 { fetch() }

fn unpack() -> Int64 {
    let (f, _) = (read_clock, 1)
    f()
}

fn invoke(work: fn() -> Int64 = fetch) -> Int64 { work() }
fn answer() -> Int64 { 42 }
fn explicit() -> Int64 { invoke(answer) }
fn omitted() -> Int64 { invoke() }

fn main() {
    let _ = indirect()
    let _ = unpack()
    let _ = explicit()
    let _ = omitted()
}
""",
        encoding="utf-8",
    )
    requests = [request("open", {"file": str(reach)}, 1), request("effects", identity=2)]
    rows = json.loads(launched("serve", stdin=b"".join(encoded(q) + b"\n" for q in requests)).splitlines()[-1])["result"]
    summaries = {row["function"]: row for row in rows}
    for name in ("indirect", "unpack", "omitted", "main"):
        assert summaries[name]["evidence"] == [{"class": "trusted-native", "via": "binding clock.ticks"}]
    assert summaries["explicit"]["evidence"] == []
    if bootstrap is not None:
        seed = subprocess.run(
            [bootstrap, "effects", reach, "--json"], stdout=subprocess.PIPE, check=True, timeout=30,
        )
        assert rows == json.loads(seed.stdout)["effects"]

    authority_commands(
        command, launched, bootstrap, authority, authority_replies["effect-rows"], manifest,
    )

    public_interface(launched, bootstrap, work)
    sarif_frontends(launcher, launched, standard, work, bootstrap)

    html = launched("doc", terms).decode()
    assert "The &lt;strong&gt;answer&lt;/strong&gt;." in html
    assert "secret" not in html

    uri = "untitled:🌿"
    text = 'fn main() {\n    let x = 1\n    let _ = "🌿{x}"\n}\n'
    line = text.splitlines()[2]
    column = len(line[:line.index("x")].encode("utf-16-le")) // 2
    point = {"textDocument": {"uri": uri}, "position": {"line": 2, "character": column}}
    version_one = {"uri": uri, "version": 1}
    hole_text = "fn main() {\n    let x = 1\n    let y: Int = ???\n    let _ = (x, y)\n}\n"
    hole_point = {"textDocument": {"uri": uri}, "position": {"line": 2, "character": 17}}
    capabilities = {
        "general": {"positionEncodings": ["utf-16"]},
        "textDocument": {
            "completion": {"completionItem": {"preselectSupport": True}},
            "codeAction": {"codeActionLiteralSupport": {"codeActionKind": {"valueSet": ["quickfix"]}}},
        },
    }
    text_document = {"uri": uri}
    actions = {
        "textDocument": text_document,
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 100}},
        "context": {"diagnostics": []},
    }
    saved_text = "fn main() {\n    let x = true\n    let _ = x\n}\n"
    saved_point = {"textDocument": text_document, "position": {"line": 2, "character": 12}}
    loose = directory / "loose"
    loose.mkdir()
    importer = loose / "importer.wzi"
    imported = loose / "imported.wzi"
    importer_text = "import imported\nfn entry() -> Int { imported.answer() }\n"
    imported_text = "pub fn answer() -> Int {\n    let value = 7\n    value\n}\n"
    broken = imported_text + "pub fn broken() -> Bool { 7 }\n"
    importer.write_text(importer_text, encoding="utf-8")
    imported.write_text(imported_text, encoding="utf-8")
    importer_doc = {"uri": importer.as_uri()}
    imported_doc = {"uri": imported.as_uri()}
    import_point = {"textDocument": imported_doc, "position": {"line": 2, "character": 5}}
    lsp_requests = [
        request("initialize", {"capabilities": capabilities}, 1, True),
        request("initialized", {}, rpc=True),
        request("textDocument/didOpen", {"textDocument": {**version_one, "text": text}}, rpc=True),
        request("textDocument/didOpen", {
            "textDocument": {**version_one, "languageId": "wizzy", "text": text},
        }, rpc=True),
        request("textDocument/definition", point, 2, True),
        request(
            "textDocument/didChange",
            {"textDocument": version_one, "contentChanges": [{"text": "unrelated"}]},
            rpc=True,
        ),
        request("textDocument/hover", point, 3, True),
        request("textDocument/completion", point, "complete", True),
        request(
            "textDocument/didChange",
            {"textDocument": {"uri": uri, "version": 2}, "contentChanges": [{"text": hole_text}]},
            rpc=True,
        ),
        request("textDocument/completion", hole_point, "ranked", True),
        request(
            "textDocument/didChange",
            {"textDocument": {"uri": uri, "version": 3},
             "contentChanges": [{"text": 'fn main(){\nprint("hi")\n}\n'}]},
            rpc=True,
        ),
        request("textDocument/codeAction", actions, "quickfix", True),
        request("textDocument/codeAction", {**actions, "context": {"diagnostics": [], "only": ["refactor"]}}, "filtered", True),
        request("textDocument/codeAction", {**actions, "context": {"diagnostics": "invalid"}}, "invalid", True),
        request("textDocument/formatting", {"textDocument": text_document, "options": {"tabSize": 4, "insertSpaces": True}}, "formatted", True),
        request("textDocument/didSave", {"textDocument": text_document, "text": saved_text}, rpc=True),
        request("textDocument/hover", saved_point, "saved", True),
        request("textDocument/didSave", {"textDocument": text_document, "text": None}, rpc=True),
        request("textDocument/didSave", {"textDocument": text_document}, rpc=True),
        request("textDocument/hover", saved_point, "retained", True),
        request("textDocument/didClose", {"textDocument": {"uri": uri}}, rpc=True),
        request("textDocument/didOpen", {
            "textDocument": {**importer_doc, "languageId": "wizzy", "version": 1, "text": importer_text},
        }, rpc=True),
        request("textDocument/didOpen", {
            "textDocument": {**imported_doc, "languageId": "wizzy", "version": 9, "text": broken},
        }, rpc=True),
        request("textDocument/hover", import_point, "before-close", True),
        request("textDocument/didClose", {"textDocument": importer_doc}, rpc=True),
        request("textDocument/hover", import_point, "after-close", True),
        request("textDocument/didClose", {"textDocument": imported_doc}, rpc=True),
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
    choices = lsp_replies["ranked"]["result"]["items"]
    selected = next(item for item in choices if item["label"] == "x")
    assert selected["sortText"] == "000x" and selected["preselect"] is True
    assert lsp_replies[1]["result"]["capabilities"]["codeActionProvider"] == {"codeActionKinds": ["quickfix"]}
    quickfix = lsp_replies["quickfix"]["result"]
    assert len(quickfix) == 1 and quickfix[0]["kind"] == "quickfix"
    assert quickfix[0]["edit"]["changes"][uri][0]["newText"] == " uses io"
    assert lsp_replies["filtered"]["result"] == []
    assert lsp_replies["invalid"]["error"]["code"] == -32602
    assert lsp_replies["formatted"]["result"][0]["newText"] == 'fn main() {\n    print("hi")\n}\n'
    assert "Bool" in lsp_replies["saved"]["result"]["contents"]["value"]
    assert lsp_replies["retained"]["result"] == lsp_replies["saved"]["result"]
    assert "Int" in lsp_replies["before-close"]["result"]["contents"]["value"]
    assert lsp_replies["after-close"]["result"] == lsp_replies["before-close"]["result"]
    assert lsp_replies[4]["result"] is None
    assert any(
        message.get("method") == "window/showMessage" and "stale" in message["params"]["message"]
        for message in messages
    )
    warnings = [message["params"]["message"] for message in messages if message.get("method") == "window/showMessage"]
    assert any("languageId" in warning for warning in warnings)
    assert any("text must be a string" in warning for warning in warnings)
    publications = [message["params"] for message in messages if message.get("method") == "textDocument/publishDiagnostics"]
    original = [publication for publication in publications if publication["uri"] == uri]
    assert original[-1] == {"uri": uri, "diagnostics": []}
    assert {"uri": uri, "version": 3, "diagnostics": []} in original
    held_import = [publication for publication in publications if publication["uri"] == imported_doc["uri"] and publication.get("version") == 9]
    assert len(held_import) == 2
    assert all(len(publication["diagnostics"]) == 1 for publication in held_import)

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
            assert "workspace" not in schemas["explain"]["properties"]
            assert "workspace" not in schemas["explained"]["properties"]
            assert call("explain", {"code": "missing-effect"})["structuredContent"] == explanation
            assert call("explained", {})["structuredContent"] == explained
            assert "workspace" in schemas["typeAt"]["required"]
            assert set(schemas["rename"]["required"]) == {"workspace", "file", "line", "column", "new_name"}
            assert call("open", {"file": str(outside)})["isError"]
            opened = call("open", {"file": "src/main.wzi"})["structuredContent"]
            handle = opened["workspace"]
            assert re.fullmatch(r"ws_[0-9a-f]{32}", handle)
            arguments = {"workspace": handle, **position}
            assert call("typeAt", arguments)["structuredContent"] == shared_answer
            empty_report = call("sarif", {"workspace": handle})["structuredContent"]
            assert empty_report["runs"][0]["results"] == []
            report = call("capabilities", {"workspace": handle, "file": "src/main.wzi"})["structuredContent"]
            assert report["program"]["inferred"] == [] and report["unsound"] is None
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
    if not __debug__:
        raise SystemExit("this test needs Python assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bootstrap", nargs="?", help="stage-0 wzi launcher or optional reference")
    parser.add_argument("--compiler", type=Path, help="run this self-hosted executable directly")
    arguments = parser.parse_args()
    compiler = arguments.compiler.resolve() if arguments.compiler is not None else None
    bootstrap = arguments.bootstrap
    if bootstrap is None and compiler is None:
        bootstrap = "wzi"
    elif bootstrap is not None and "/" in bootstrap:
        bootstrap = Path(bootstrap).resolve()
    with tempfile.TemporaryDirectory(prefix="wzi-frontends-") as scratch:
        run(Path(scratch), bootstrap, compiler)
    print("Wizzy tool frontends passed")

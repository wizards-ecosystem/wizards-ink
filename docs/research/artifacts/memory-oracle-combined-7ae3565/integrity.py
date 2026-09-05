import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess


def require(condition, message):
    if not condition:
        raise ValueError(message)


def pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(data):
    return json.loads(data, object_pairs_hook=pairs)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def local(root, name):
    path = PurePosixPath(name)
    require(name == path.as_posix() and path.parts and not path.is_absolute(), f"invalid path: {name}")
    require(".." not in path.parts and "\\" not in name and ":" not in name, f"nonlocal path: {name}")
    result = root / name
    require(result.resolve().is_relative_to(root.resolve()), f"escaped path: {name}")
    for item in (result, *result.parents):
        if item == root:
            break
        require(not item.is_symlink() and not getattr(item, "is_junction", lambda: False)(), f"linked path: {name}")
    return result


def identity(data, size, digest, name):
    require(len(data) == size and sha(data) == digest, f"identity differs: {name}")


def patch_files(data):
    files = {}
    current = None
    for line in data.splitlines(keepends=True):
        match = re.fullmatch(rb"diff --git a/(.+) b/\1\n", line)
        if match:
            current = match[1].decode()
            require(current not in files, "duplicate patch path")
            files[current] = []
        else:
            require(current is not None, "patch lacks file header")
            files[current].append(line)
    return files


def apply_hunks(before, lines):
    original = before.splitlines(keepends=True)
    output = []
    position = 0
    at = 0
    while at < len(lines) and not lines[at].startswith(b"@@"):
        require(lines[at].startswith((b"new file mode ", b"index ", b"--- ", b"+++ ")), "unexpected patch metadata")
        at += 1
    require(at < len(lines), "patch has no hunks")
    while at < len(lines):
        match = re.fullmatch(rb"@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@[^\n]*\n", lines[at])
        require(match is not None, "invalid patch hunk")
        start, count, target, added = [int(value) if value is not None else 1 for value in match.groups()]
        index = start if count == 0 else start - 1
        require(position <= index <= len(original), "patch hunk outside base")
        output.extend(original[position:index])
        position = index
        require(len(output) == (target if added == 0 else target - 1), "patch target offset differs")
        consumed = emitted = 0
        at += 1
        while at < len(lines) and not lines[at].startswith(b"@@"):
            line = lines[at]
            require(line[:1] in (b" ", b"+", b"-"), "invalid patch content")
            if line[:1] in (b" ", b"-"):
                require(position < len(original) and original[position] == line[1:], "patch base differs")
                position += 1
                consumed += 1
            if line[:1] in (b" ", b"+"):
                output.append(line[1:])
                emitted += 1
            at += 1
        require((consumed, emitted) == (count, added), "patch hunk counts differ")
    output.extend(original[position:])
    return b"".join(output)


def git_blobs(repository, commit, names):
    request = "".join(f"{commit}:{name}\n" for name in names).encode()
    raw = subprocess.run(["git", "-C", str(repository), "cat-file", "--batch"], input=request, stdout=subprocess.PIPE, check=True).stdout
    result = {}
    at = 0
    for name in names:
        end = raw.index(b"\n", at)
        header = raw[at:end].decode().split()
        at = end + 1
        if header[-1] == "missing":
            result[name] = None
            continue
        require(header[1] == "blob", "Git object is not a blob")
        size = int(header[2])
        result[name] = raw[at:at + size]
        require(len(result[name]) == size and raw[at + size:at + size + 1] == b"\n", "truncated Git blob")
        at += size + 1
    require(at == len(raw), "unexpected Git batch output")
    return result


def aggregate(rows):
    digest = hashlib.sha256()
    for row in rows:
        digest.update(json.dumps(row, sort_keys=True).encode())
    return digest.hexdigest()



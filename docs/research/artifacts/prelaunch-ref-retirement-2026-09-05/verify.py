import argparse
from functools import cache
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile


HERE = Path(__file__).resolve().parent
ANCHOR = '1cfabc219910fc4018c60b3183c3614e3ea57eeb'
DEPENDENCY = 'dcf65dcbad020eeed1442335d6f117dc6b8fac22'
COMPILER = '4a963e77487e07260925ef9abf6514c2641b718cba071bae3f9887d56ac1b5f1'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def identity(raw):
    return {'bytes': len(raw), 'sha256': hashlib.sha256(raw).hexdigest()}


def safe(name):
    path = PurePosixPath(name)
    require(name and not path.is_absolute() and str(path) == name, 'Noncanonical path')
    require('\\' not in name and ':' not in name and all(p not in {'', '.', '..'} for p in path.parts), 'Unsafe path')
    return name


def unpack(raw):
    result = {}
    with tarfile.open(fileobj=io.BytesIO(raw), mode='r:') as tar:
        for member in tar:
            name = safe(member.name)
            require(member.isfile() and name not in result, 'Duplicate or nonregular tar member')
            require(member.mode == 0o644 and member.uid == member.gid == member.mtime == 0, 'Unexpected tar metadata')
            require(not member.uname and not member.gname and not member.pax_headers, 'Unexpected tar ownership/extensions')
            result[name] = tar.extractfile(member).read()
            require(len(result[name]) == member.size, 'Truncated tar member')
    require(list(result) == sorted(result), 'Unsorted tar members')
    return result


def reconstruct(base, patch, path):
    header = f'diff --git a/{path} b/{path}\n'.encode()
    parts = [b'diff --git ' + part for part in patch.split(b'diff --git ')[1:]]
    selected = [part for part in parts if part.startswith(header)]
    require(len(selected) == 1, 'Expected one exact Cargo patch section')
    lines, original = selected[0].splitlines(keepends=True), base.splitlines(keepends=True)
    output, cursor, i, hunks = [], 0, 0, 0
    while i < len(lines):
        match = re.match(rb'@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@', lines[i])
        if not match:
            i += 1
            continue
        start = int(match[1]) - 1
        require(start >= cursor, 'Overlapping Cargo patch hunks')
        output.extend(original[cursor:start])
        cursor, consumed, produced = start, 0, 0
        i += 1
        while i < len(lines) and not lines[i].startswith(b'@@ '):
            prefix, value = lines[i][:1], lines[i][1:]
            require(prefix in {b' ', b'-', b'+'}, 'Unsupported Cargo patch line')
            if prefix in {b' ', b'-'}:
                require(cursor < len(original) and original[cursor] == value, 'Cargo patch context mismatch')
                cursor += 1
                consumed += 1
            if prefix in {b' ', b'+'}:
                output.append(value)
                produced += 1
            i += 1
        require((consumed, produced) == (int(match[2] or b'1'), int(match[4] or b'1')), 'Cargo patch hunk count mismatch')
        hunks += 1
    require(hunks > 0, 'Missing Cargo patch hunks')
    output.extend(original[cursor:])
    return b''.join(output)


class GitReader:
    def __init__(self, repository):
        self.repository = repository
        self.environment = dict(os.environ, GIT_OPTIONAL_LOCKS='0')
        self.process = subprocess.Popen(['git', '-C', str(repository), 'cat-file', '--batch'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=self.environment)

    def command(self, *args):
        return subprocess.check_output(['git', '-C', str(self.repository), *args], env=self.environment)

    @cache
    def tree(self, commit):
        require(re.fullmatch(r'[0-9a-f]{40}', commit), 'Invalid commit identity')
        result = {}
        for entry in self.command('ls-tree', '-rz', commit).split(b'\0'):
            if entry:
                metadata, name = entry.split(b'\t', 1)
                mode, kind, oid = metadata.decode().split()
                if kind == 'blob':
                    result[name.decode()] = oid
        return result

    @cache
    def blob(self, oid):
        self.process.stdin.write((oid + '\n').encode())
        self.process.stdin.flush()
        actual, kind, size = self.process.stdout.readline().decode().split()
        require(actual == oid and kind == 'blob', 'Unexpected Git object')
        raw = self.process.stdout.read(int(size))
        require(len(raw) == int(size) and self.process.stdout.read(1) == b'\n', 'Truncated Git blob')
        return raw

    def source(self, commit, path):
        return self.blob(self.tree(commit)[safe(path)])

    def close(self):
        self.process.stdin.close()
        require(self.process.wait() == 0, 'Git reader failed')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--repository', type=Path)
    args = parser.parse_args()
    manifest = json.loads((HERE / 'archive.json').read_bytes())
    require(manifest['schemaVersion'] == 1 and manifest['historicalGitAnchor'] == ANCHOR, 'Unknown archive scope')
    actual = set()
    for path in HERE.iterdir():
        require(path.is_file() and not path.is_symlink(), 'Unexpected archive directory or link')
        actual.add(path.name)
    storage = manifest['storage']
    require(actual == {'archive.json', safe(storage['path'])} | set(manifest['supportFiles']), 'Outer file set mismatch')
    for name, expected in manifest['supportFiles'].items():
        require(identity((HERE / safe(name)).read_bytes()) == expected, 'Support identity mismatch')
    compressed = (HERE / storage['path']).read_bytes()
    require(identity(compressed) == storage['stored'] and compressed[4:8] == b'\0\0\0\0', 'Storage identity mismatch')
    tar_raw = gzip.decompress(compressed)
    require(identity(tar_raw) == storage['tar'], 'Raw tar identity mismatch')
    files = unpack(tar_raw)
    require(set(files) == set(manifest['members']) and len(files) == 32, 'Payload file set mismatch')
    require(sum(map(len, files.values())) == manifest['rawPayloadBytes'], 'Raw payload size mismatch')
    for name, expected in manifest['members'].items():
        require(identity(files[safe(name)]) == expected, 'Payload identity mismatch')

    refs = {name[5:]: raw for name, raw in files.items() if name.startswith('refs/')}
    packet = json.loads(refs['packet.json'])
    require(len(refs) == 26 and set(refs) == set(packet['files']) | {'packet.json'}, 'Ref packet population mismatch')
    for name, expected in packet['files'].items():
        require(identity(refs[safe(name)]) == expected, 'Ref packet member mismatch')
    require(identity(refs['packet.json']) == manifest['refPacket']['manifestIdentity'], 'Ref packet manifest mismatch')
    for row in json.loads(refs['observations.json']):
        require(row['exit'] == 0 and identity(refs[safe(row['file'])]) == row['stdout'], 'Observation output mismatch')
        require(identity(refs[safe(row['file']) + '.stderr']) == row['stderr'], 'Observation stderr mismatch')
    disposition = json.loads(refs['disposition.json'])
    require(disposition['anchor'] == ANCHOR and disposition['repository']['isPrivate'], 'Historical ref scope mismatch')
    require(disposition['pr10']['state'] == 'OPEN' and disposition['pr10']['isDraft'], 'Historical PR10 preservation mismatch')
    require(len(disposition['worktrees']) == 18 and len(disposition['localBranchesToRetire']) == 15 and len(disposition['remoteComponentBranchesToRetire']) == 6, 'Historical cleanup population mismatch')
    salsa = json.loads(refs['salsa-reconciliation.json'])
    raw_commit = refs['pr6-source/commit.raw']
    require(hashlib.sha1(b'commit ' + str(len(raw_commit)).encode() + b'\0' + raw_commit).hexdigest() == DEPENDENCY, 'Original dependency commit mismatch')
    require(salsa['dependencyCommit'] == DEPENDENCY and not salsa['dependencyCommitIsAnchorAncestor'], 'Historical dependency ancestry label mismatch')
    for name in ['Cargo.toml', 'Cargo.lock']:
        require(reconstruct(refs['pr6-source/before/' + name], refs['pr6-source/patch.diff'], name) == refs['pr6-source/after/' + name], 'Dependency Cargo reconstruction mismatch')

    gate_files = {name[5:]: raw for name, raw in files.items() if name.startswith('gate/')}
    require(set(gate_files) == {'run.py', 'attempt-01/gate.json', 'attempt-01/compiler-inputs.json', 'attempt-01/fmt.log', 'attempt-01/clippy.log', 'attempt-01/tests.log'}, 'Gate packet population mismatch')
    require(set(files) == {'refs/' + name for name in refs} | {'gate/' + name for name in gate_files}, 'Unjoined payload file')
    gate = json.loads(gate_files['attempt-01/gate.json'])
    compiler = json.loads(gate_files['attempt-01/compiler-inputs.json'])
    require(gate['head'] == ANCHOR and gate['passed'] and gate['finishedUtc'], 'Gate completion/source mismatch')
    require(identity(gate_files['run.py'])['sha256'] == gate['runnerSha256'], 'Gate runner mismatch')
    require(gate['compilerInputCount'] == len(compiler['files']) == 1608, 'Compiler input count mismatch')
    require(gate['compilerInputsSha256'] == compiler['sha256'] == COMPILER, 'Compiler input identity mismatch')
    names = [safe(row['file']) for row in compiler['files']]
    require(len(set(names)) == 1608, 'Duplicate compiler input path')
    digest = hashlib.sha256()
    for row in compiler['files']:
        require(set(row) == {'file', 'sha256'} and re.fullmatch(r'[0-9a-f]{64}', row['sha256']), 'Invalid compiler row')
        digest.update(json.dumps(row, sort_keys=True).encode())
    require(digest.hexdigest() == COMPILER, 'Compiler map aggregate mismatch')
    commands = [('fmt', ['cargo', 'fmt', '--all']), ('clippy', ['cargo', 'clippy', '--all-targets', '--locked', '--', '-D', 'warnings']), ('tests', ['cargo', 'test', '--locked', '--no-fail-fast'])]
    require(len(gate['commands']) == 3 and all(value is None for value in gate['environment'].values()), 'Unexpected gate command/environment scope')
    for row, (name, command) in zip(gate['commands'], commands):
        require(row['name'] == name and row['command'] == command and row['exitCode'] == 0 and row['compilerInputsStable'], 'Gate command result mismatch')
        require(identity(gate_files['attempt-01/' + name + '.log'])['sha256'] == row['logSha256'], 'Gate log identity mismatch')
    groups = re.findall(rb'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;', gate_files['attempt-01/tests.log'], re.M)
    totals = dict(zip(('passed', 'failed', 'ignored'), (sum(int(row[i]) for row in groups) for i in range(3))))
    require(totals == gate['tests'] == {'passed': 1595, 'failed': 0, 'ignored': 3} and len(groups) == gate['testGroups'] == 74, 'Retained test log recount mismatch')

    source_count = 0
    if args.repository:
        reader = GitReader(args.repository.resolve(strict=True))
        try:
            tree = reader.tree(ANCHOR)
            expected = {p for p in tree if p in {'Cargo.toml', 'Cargo.lock', 'rust-toolchain', 'rust-toolchain.toml', 'build.rs'} or p.startswith('.cargo/') or (p.startswith('crates/') and 'target' not in PurePosixPath(p).parts)}
            require(set(names) == expected, 'Compiler Git path population mismatch')
            for row in compiler['files']:
                require(identity(reader.source(ANCHOR, row['file']))['sha256'] == row['sha256'], 'Compiler Git source mismatch')
                source_count += 1
            require(identity(reader.source(ANCHOR, 'evals/leetcode/harness/evidence.py'))['sha256'] == gate['helperSha256'], 'Shared gate helper mismatch')
            for worktree in disposition['worktrees']:
                reader.command('merge-base', '--is-ancestor', worktree['head'], ANCHOR)
            require(reader.command('cat-file', 'commit', DEPENDENCY) == raw_commit, 'Dependency Git object mismatch')
            for phase, commit in [('before', salsa['dependencyParent']), ('after', DEPENDENCY)]:
                for name in ['Cargo.toml', 'Cargo.lock']:
                    require(reader.source(commit, name) == refs['pr6-source/' + phase + '/' + name], 'Dependency source/Git mismatch')
            for row in salsa['dependencyComparison']:
                require(identity(reader.source(row['commit'], 'Cargo.toml')) == row['manifestIdentity'], 'Salsa manifest join mismatch')
                require(identity(reader.source(row['commit'], 'Cargo.lock')) == row['lockIdentity'], 'Salsa lockfile join mismatch')
            for row in salsa['apiAdaptations']:
                require(identity(reader.source(row['integratedAt'], row['path'])) == row['identity'], 'Salsa integration source mismatch')
                require(identity(reader.source(ANCHOR, row['path'])) == row['identity'], 'Salsa anchor source mismatch')
        finally:
            reader.close()
    print(json.dumps({'verified': True, 'payloadFiles': len(files), 'refPacketFiles': len(refs), 'gateFiles': len(gate_files), 'retainedTestTotals': totals, 'retainedTestGroups': len(groups), 'compilerSourceJoinsRechecked': source_count, 'repositoryObjectsRechecked': bool(args.repository), 'currentGitHubStateRechecked': False, 'originalWorktreesOrProducersUsed': False, 'cleanupPerformed': False}))


if __name__ == '__main__':
    main()

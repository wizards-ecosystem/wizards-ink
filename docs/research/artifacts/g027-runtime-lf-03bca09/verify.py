"""Verify the LF source bridge as data; no captured producer is executed."""
import gzip
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import sys

PREDECESSOR = 'd504aa5093d8f16b7589cb4ae096cc8745205c77826401dcdeb493addb7316bb'
SOURCE = 'crates/wizc/src/native/continuation.rs'
DOCUMENT = 'docs/research/guest-depth-runtime-2026-09-05.md'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def identity(raw):
    return {'bytes': len(raw), 'sha256': hashlib.sha256(raw).hexdigest()}


def no_links(path):
    require(os.name != 'nt' or hasattr(Path, 'is_junction'), 'Windows verification needs Python 3.12 or later')
    for part in (path, *path.parents):
        require(not part.is_symlink() and not (hasattr(part, 'is_junction') and part.is_junction()),
                f'linked path: {part}')


def local_name(name):
    path = PurePosixPath(name)
    require(bool(name) and name != '.' and not path.is_absolute() and str(path) == name
            and '..' not in path.parts and ':' not in name and '\\' not in name,
            f'nonlocal path: {name}')
    return path


def checked(raw, expected, label):
    require(identity(raw) == expected, f'identity mismatch: {label}')
    return raw


def compiler_map(value):
    digest = hashlib.sha256()
    names = []
    for row in value['files']:
        require(set(row) == {'file', 'sha256'}, 'unexpected compiler map row')
        local_name(row['file'])
        names.append(row['file'])
        digest.update(json.dumps(row, sort_keys=True).encode())
    require(len(names) == len(set(names)) and digest.hexdigest() == value['sha256'],
            'compiler map population or aggregate mismatch')
    return {row['file']: row['sha256'] for row in value['files']}


def verify(folder):
    no_links(folder)
    folder = folder.resolve()
    manifest = json.loads((folder / 'inventory.json').read_bytes())
    actual = set()
    for path in folder.rglob('*'):
        no_links(path)
        if path.is_file() and path != folder / 'inventory.json':
            actual.add(path.relative_to(folder).as_posix())
    require(actual == set(manifest['files']), 'bridge file inventory mismatch')
    for name, row in manifest['files'].items():
        checked((folder / local_name(name)).read_bytes(), row, name)

    def raw(name):
        row = manifest['payloads'][name]
        return checked(gzip.decompress((folder / local_name(row['stored'])).read_bytes()), row['raw'], name)

    def load(name):
        return json.loads(raw(name))

    require({row['stored'] for row in manifest['payloads'].values()}
            == {name for name in actual if name.startswith('payload/')}, 'payload file references differ')

    predecessor = folder.parent / 'g027-runtime-03bca09'
    no_links(predecessor)
    previous_inventory = (predecessor / 'archive.json').read_bytes()
    require(identity(previous_inventory)['sha256'] == PREDECESSOR, 'predecessor archive identity mismatch')
    previous_files = json.loads(previous_inventory)['files']

    def stored(name):
        path = predecessor / local_name(name)
        no_links(path)
        return checked(path.read_bytes(), previous_files[name], name)

    originals = json.loads(stored('originals.json'))['logicalFiles']
    composition = json.loads(stored('composition.json'))

    def previous(name):
        row = originals[name]
        return checked(gzip.decompress(stored(row['object'])), row['raw'], name)

    old_map = json.loads(previous(composition['compilerMap']))
    new_map = load('gate/compiler-inputs-frozen.json')
    old = compiler_map(old_map)
    new = compiler_map(new_map)
    require(old.keys() == new.keys() and len(new) == 1608
            and [name for name in old if old[name] != new[name]] == [SOURCE], 'unexpected compiler delta')
    before, after = raw('before.rs'), raw('after.rs')
    require(before == previous(SOURCE) and before.count(b'\r\n') == before.count(b'\r') == 386
            and before.replace(b'\r\n', b'\n') == after, 'source is not the sole CRLF normalization')
    require(identity(before)['sha256'] == old[SOURCE] and identity(after)['sha256'] == new[SOURCE],
            'normalization source map mismatch')
    for name, digest in new.items():
        require(identity(after if name == SOURCE else previous(name))['sha256'] == digest,
                f'normalized compiler source mismatch: {name}')
    normalization = load('normalization.json')
    require(normalization['file'] == SOURCE and normalization['crlfPairs'] == 386
            and normalization['before'] == identity(before) and normalization['after'] == identity(after),
            'normalization record mismatch')
    blob = hashlib.sha1(b'blob ' + str(len(after)).encode() + b'\0' + after).hexdigest()
    require(blob == normalization['stagedBlob'] == 'd798f94e15468810a3630c53d1eb4878be84c674',
            'normalized Git blob mismatch')
    gate = load('gate/gate.json')
    require(gate['passed'] is True and gate['finishedUtc'] and gate['inputsStableAfterFormat'] is True
            and gate['base'] == composition['base']
            and gate['compilerInputsSha256'] == new_map['sha256'] and gate['compilerInputCount'] == len(new),
            'LF gate is not terminal on the selected source map')
    require([row['name'] for row in gate['commands']] == ['fmt', 'clippy', 'tests'], 'gate sequence mismatch')
    require([row['command'] for row in gate['commands']] == [
        ['cargo', 'fmt', '--all'], ['cargo', 'clippy', '--all-targets', '--locked', '--', '-D', 'warnings'],
        ['cargo', 'test', '--locked', '--no-fail-fast']], 'gate command arguments differ')
    for row in gate['commands']:
        require(row['exitCode'] == 0 and row['inputsStable'] is True
                and identity(raw('gate/' + row['name'] + '.log'))['sha256'] == row['logSha256'],
                'gate command or log mismatch')
    frozen = load('gate/inputs-frozen.json')
    require(frozen == load('gate/inputs-before-format.json') == load('gate/inputs-after.json'),
            'LF gate working-tree inputs changed')
    frozen_map = {row['file']: row['sha256'] for row in frozen}
    require(all(frozen_map[name] == digest for name, digest in new.items()), 'gate working/compiler map mismatch')
    require(identity(raw('runner.py'))['sha256'] == gate['runnerSha256']
            and identity(raw('helper.py'))['sha256'] == gate['helperSha256'], 'gate tooling mismatch')
    groups = re.findall(rb'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;',
                        raw('gate/tests.log'), re.M)
    counts = dict(zip(('passed', 'failed', 'ignored'),
                      (sum(int(row[index]) for row in groups) for index in range(3))))
    require(counts == gate['tests'] == {'passed': 1595, 'failed': 0, 'ignored': 3}
            and len(groups) == gate['testGroups'] == 74, 'LF gate test recount mismatch')
    doc_before, doc_after = raw('runtime-record-before.md'), raw('runtime-record-after.md')
    previous_doc = str(PurePosixPath(composition['site']['docsSourceMap']).parent / 'source' / DOCUMENT)
    require(doc_before == previous(previous_doc) and identity(doc_before)['sha256'] == frozen_map[DOCUMENT]
            and doc_after.startswith(doc_before) and doc_after != doc_before,
            'later explanatory document is not the scoped append-only supplement')
    return {'compilerInputs': len(new), 'compilerAggregate': new_map['sha256'], 'soleChangedFile': SOURCE,
            'normalizedBlob': blob, 'tests': counts, 'testGroups': len(groups),
            'documentScope': 'Later explanatory append; no retrospective site or gate attestation.'}


if __name__ == '__main__':
    print(json.dumps(verify(Path(sys.argv[1]) if len(sys.argv) == 2 else Path(__file__).absolute().parent), indent=2))

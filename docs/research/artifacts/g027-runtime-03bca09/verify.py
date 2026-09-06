"""Portable G027 archive integrity; never executes retained helpers or artifacts."""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re

BASE = '03bca09aee95b72016fd1c1475e0625a6cf99fe7'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def identity(raw):
    return {'bytes': len(raw), 'sha256': hashlib.sha256(raw).hexdigest()}


def no_links(path):
    require(os.name != 'nt' or hasattr(Path, 'is_junction'),
            'Windows path checks require Python 3.12 or later')
    for ancestor in (path, *path.parents):
        require(not ancestor.is_symlink()
                and not (hasattr(ancestor, 'is_junction') and ancestor.is_junction()),
                f'path contains a symbolic link or junction: {ancestor}')


def local(path, root):
    no_links(path)
    resolved = path.resolve()
    require(resolved.is_relative_to(root), f'path escapes its selected root: {path}')
    return resolved


def relative(name):
    path = PurePosixPath(name)
    require(bool(name) and name != '.' and not path.is_absolute() and str(path) == name
            and '..' not in path.parts and '\\' not in name and ':' not in name,
            f'nonlocal or noncanonical path: {name!r}')
    return path


def checked(raw, expected, label):
    require(identity(raw) == expected, f'identity mismatch: {label}')
    return raw


def map_identity(value):
    digest = hashlib.sha256()
    names = set()
    for row in value['files']:
        require(set(row) == {'file', 'sha256'}, 'unexpected input-map row')
        relative(row['file'])
        require(row['file'] not in names, 'duplicate input-map path')
        names.add(row['file'])
        digest.update(json.dumps(row, sort_keys=True).encode())
    require(digest.hexdigest() == value['sha256'], 'input-map aggregate mismatch')
    return {'sha256': value['sha256'], 'count': len(names)}


def verify_gates(records, composition):
    def raw(name):
        relative(name)
        require(name in records, f'missing logical payload: {name}')
        return records[name]

    def load(name):
        return json.loads(raw(name))

    combined_name = composition['combinedGate']
    combined_dir = str(relative(combined_name).parent)
    extended_name = composition['extendedGate']
    extended_dir = str(relative(extended_name).parent)
    combined = load(combined_name)
    extended = load(extended_name)
    compiler = load(composition['compilerMap'])
    compiler_id = map_identity(compiler)
    require(composition['compilerSourcePaths'] == sorted(row['file'] for row in compiler['files']),
            'composition compiler source population mismatch')
    require(combined.get('passed') is True and combined.get('finishedUtc')
            and combined.get('inputsStableAfterFormat') is True,
            'combined gate is not terminal and passed')
    require(combined['base'] == composition['base'] == BASE, 'unexpected source base')
    require(combined['compilerInputsSha256'] == compiler_id['sha256']
            and combined['compilerInputCount'] == compiler_id['count'], 'combined map mismatch')
    require([row['name'] for row in combined['commands']] == ['fmt', 'clippy', 'tests'],
            'combined command sequence mismatch')
    for row in combined['commands']:
        require(row['exitCode'] == 0 and (row['name'] == 'fmt' or row['inputsStable']),
                'combined command did not pass on stable inputs')
        require(identity(raw(f"{combined_dir}/{row['name']}.log"))['sha256'] == row['logSha256'],
                'combined log mismatch')
    require(load(f'{combined_dir}/inputs-frozen.json') == load(f'{combined_dir}/inputs-after.json'),
            'combined working-tree inputs differ after formatting')
    groups = re.findall(rb'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;',
                        raw(f'{combined_dir}/tests.log'), re.M)
    counts = dict(zip(('passed', 'failed', 'ignored'),
                      (sum(int(row[index]) for row in groups) for index in range(3))))
    require(bool(groups) and counts == combined['tests'] and len(groups) == combined['testGroups']
            and counts['failed'] == 0, 'combined test recount mismatch')
    for row in compiler['files']:
        require(identity(raw(row['file']))['sha256'] == row['sha256'],
                f'raw final compiler source mismatch: {row["file"]}')
    require(extended.get('passed') is True and extended.get('finishedUtc')
            and extended.get('inputsStable') is True and extended.get('binaryStable') is True,
            'extended gate is not terminal and passed')
    require(extended['head'] == BASE and extended['combinedGateSha256'] == identity(raw(combined_name))['sha256']
            and extended['combinedCompilerMapSha256'] == identity(raw(composition['compilerMap']))['sha256'],
            'extended prerequisite identity mismatch')
    require(load(f'{extended_dir}/combined-gate.json') == combined
            and load(f'{extended_dir}/combined-compiler-inputs.json') == compiler,
            'extended copied prerequisite mismatch')
    inputs = load(f'{extended_dir}/inputs-before.json')
    require(inputs == load(f'{extended_dir}/inputs-after.json') and inputs['compiler'] == compiler,
            'extended before/after/compiler maps differ')
    validation_id = map_identity(inputs['validation'])
    require(composition['extendedValidationInputPaths'] == sorted(row['file'] for row in inputs['validation']['files']),
            'composition validation source population mismatch')
    for row in inputs['validation']['files']:
        require(identity(raw(row['file']))['sha256'] == row['sha256'],
                f'extended raw validation input mismatch: {row["file"]}')
    expected_identity = {'compiler': compiler_id, 'validation': validation_id}
    require(extended['inputs'] == expected_identity, 'extended aggregate identity mismatch')
    corpus = sorted(row['file'] for row in inputs['validation']['files']
                    if str(PurePosixPath(row['file']).parent) in {'examples/v0.1', 'examples/v0.2', 'examples/v0.3'}
                    and row['file'].endswith('.wzi'))
    require(bool(corpus) and extended['corpus'] == corpus, 'extended corpus population mismatch')
    expected_commands = [
        'git-head', 'git-status', 'installed-toolchains', 'rustc-1.97.1', 'cargo-1.97.1',
        'rustc-1.95.0', 'cargo-1.95.0', 'installed-targets', 'stack-profile-clippy',
        'msrv-default', 'msrv-stack-profile', 'wasm-lib-clippy', 'bare-runtime', 'release-cli',
        'cli-version', *(f'corpus-{index:03}' for index in range(1, len(corpus) + 1)),
        'corpus-fmt', 'portable-first', 'portable-second',
        'package-wizrt', 'package-wizc', 'package-wizrun', 'package-wzi',
    ]
    require([row['name'] for row in extended['commands']] == expected_commands,
            'extended command sequence mismatch')
    for row in extended['commands']:
        require(row['exitCode'] == 0 and row['timedOut'] is False and row['inputsStable']
                and row.get('binaryStable', True) and not row.get('processError')
                and row['inputsBefore'] == row['inputsAfter'] == expected_identity,
                'extended command failed or changed inputs')
        for stream in ('stdout', 'stderr'):
            require(identity(raw(f"{extended_dir}/{row['name']}.{stream}.log"))['sha256'] == row[f'{stream}Sha256'],
                    'extended raw log mismatch')
    checks = extended['checks']
    require([row['name'] for row in checks] == ['portable-equality', 'package-licences-wizrt',
            'package-licences-wizc', 'package-licences-wizrun', 'package-licences-wzi']
            and all(row['passed'] is True for row in checks), 'extended completion checks missing')
    portable = [raw(f'{extended_dir}/portable/{name}/program.wzb') for name in ('first', 'second')]
    require(portable[0] == portable[1], 'portable artifact bytes differ')
    for output, expected in zip(portable, checks[0]['outputs'], strict=True):
        checked(output, {'bytes': expected['bytes'], 'sha256': expected['sha256']}, 'portable artifact')
    source = raw(checks[0]['source'])
    require(identity(source)['sha256'] == checks[0]['sourceSha256']
            and all(raw(f'{extended_dir}/portable/{name}/main.wzi') == source for name in ('first', 'second')),
            'portable fixture identity mismatch')
    messages = [json.loads(line) for line in raw(f'{extended_dir}/release-cli.stdout.log').splitlines() if line.strip()]
    executables = [row['executable'] for row in messages if row.get('reason') == 'compiler-artifact'
                   and row.get('target', {}).get('name') == 'wzi' and row.get('executable')]
    require(executables == [extended['binary']['path']], 'release executable selection mismatch')
    helpers = {identity(value)['sha256'] for name, value in records.items() if name.endswith('.py')}
    shared_hash = identity(raw('evals/leetcode/harness/evidence.py'))['sha256']
    require(combined['helperSha256'] == extended['helperSha256'] == shared_hash
            and combined['runnerSha256'] in helpers and extended['runnerSha256'] in helpers,
            'final gate helper identity missing')
    return {'compilerInputs': compiler_id['count'], 'compilerSha256': compiler_id['sha256'],
            'combinedTests': counts, 'combinedTestGroups': len(groups),
            'cliCorpusFiles': len(corpus), 'extendedCommands': len(expected_commands)}


def verify_site(records, composition):
    def raw(name):
        relative(name)
        require(name in records, f'missing selected site payload: {name}')
        return records[name]

    def load(name):
        return json.loads(raw(name))

    def digest(name):
        return identity(raw(name))['sha256']

    def rows(value, keys):
        require(isinstance(value, list) and bool(value), 'empty or malformed site input map')
        names = []
        for row in value:
            require(set(row) == keys, 'unexpected site input row')
            relative(row['file'])
            names.append(row['file'])
        require(names == sorted(set(names)), 'site map paths are duplicated or unordered')
        return names

    selected = composition['site']
    map_name = selected['docsSourceMap']
    capture_name = selected['docsSourceCapture']
    doc_rows = load(map_name)
    doc_names = rows(doc_rows, {'file', 'bytes', 'sha256'})
    require(all(not name.startswith(('target/', 'docs/research/artifacts/')) for name in doc_names),
            'final docs map includes evidence output')
    capture = load(capture_name)
    require(capture['schema'] == 1 and capture['head'] == BASE
            and capture['inputsStable'] is True and capture['capturedUtc']
            and capture['sourceRoot'] == 'source'
            and capture['inputPaths'] == len(doc_rows)
            and capture['inputsSha256'] == digest(map_name), 'final docs capture mismatch')
    source_prefix = str(relative(map_name).parent / 'source') + '/'
    require(str(relative(capture_name).parent) == str(relative(map_name).parent),
            'docs map and capture must share a packet')
    expected_sources = {source_prefix + name for name in doc_names}
    require(expected_sources == {name for name in records if name.startswith(source_prefix)},
            'captured docs source population mismatch')
    for row in doc_rows:
        checked(raw(source_prefix + row['file']),
                {'bytes': row['bytes'], 'sha256': row['sha256']}, row['file'])
    require(selected['docsSourcePaths'] == doc_names, 'selected docs source paths differ')
    source_binding = {'map': map_name, 'mapSha256': digest(map_name),
                      'capture': capture_name, 'captureSha256': digest(capture_name)}
    scripts = {identity(value)['sha256'] for name, value in records.items() if name.endswith('.py')}
    require(capture['runnerSha256'] in scripts
            and capture['originalRunnerSha256'] in scripts, 'docs capture runner bytes missing')
    records_by_mode = {}
    for mode, key in [('check', 'checkRecord'), ('build', 'buildRecord')]:
        record_name = selected[key]
        parent = str(relative(record_name).parent)
        record = load(record_name)
        require(record['mode'] == mode and record['head'] == BASE
                and record['passed'] is True and record['exit'] == 0
                and record['timedOut'] is False and record['inputsStable'] is True
                and record['toolsStable'] is True
                and record['finishedUtc'], f'final site {mode} is not terminal and passed')
        require(record['sourceCapture'] == source_binding, f'site {mode} capture binding mismatch')
        require(raw(f'{parent}/inputs-before.json') == raw(f'{parent}/inputs-after.json') == raw(map_name)
                and record['inputsBeforeSha256'] == record['inputsAfterSha256'] == digest(map_name)
                and record['inputPaths'] == len(doc_rows), f'site {mode} scoped inputs differ')
        log = raw(f'{parent}/command.log')
        require(record['logSha256'] == identity(log)['sha256'], f'site {mode} log mismatch')
        counts = {key.decode(): int(value) for key, value in re.findall(
            rb'(?:#|\xe2\x84\xb9)\s+(tests|pass|fail|cancelled|skipped|todo)\s+(\d+)', log)}
        require(counts == record['reportedTestCounts'] and counts.get('tests', 0) > 0
                and counts.get('fail') == counts.get('cancelled') == 0,
                f'site {mode} Node test recount mismatch')
        require(record['runnerSha256'] in scripts and record['runnerSha256'] == capture['runnerSha256'],
                f'site {mode} runner identity mismatch')
        require(record['originalRunnerSha256'] == capture['originalRunnerSha256']
                and record['environment'] == capture['environment']
                and record['documentationIdentityEnvironment'] == capture['documentationIdentityEnvironment'],
                f'site {mode} captured environment/runner mismatch')
        require(record['environment']['SITE_PUBLIC'] == '0'
                and record['node']['version'] == 'v24.20.0'
                and record['node']['sha256'] == '5c976096e04e5c2c1f091938926234cc9fbebfe9787ddd149351b3b0ecc707b5'
                and record['corepack']['sha256'] == '7c2a67995976b5b592b611d8b236e3b0633bd654fb49aedd96c6eb7ce04c9cbb'
                and record['pnpmVersion'] == '11.25.0'
                and record['command'] == [record['node']['path'], record['corepack']['path'], mode],
                f'site {mode} profile/command mismatch')
        records_by_mode[mode] = record
    check = records_by_mode['check']
    build = records_by_mode['build']
    require(check['node'] == build['node'] and check['corepack'] == build['corepack']
            and check['environment'] == build['environment'], 'final site tooling profiles differ')

    examples_name = selected['examplesRecord']
    examples_dir = str(relative(examples_name).parent)
    examples = load(examples_name)
    require(examples['exitCode'] == 0 and examples['finishedUtc']
            and examples['inputsStable'] is True and examples['compilerStable'] is True
            and examples['binaryStable'] is True, 'site examples are not terminal and passed')
    example_rows = load(f'{examples_dir}/inputs-before.json')
    example_names = rows(example_rows, {'file', 'sha256'})
    execution_prefixes = ('site/', 'examples/', 'scripts/')
    old_execution_inputs = {row['file']: row['sha256'] for row in example_rows
                            if row['file'].startswith(execution_prefixes)}
    final_execution_inputs = {row['file']: row['sha256'] for row in doc_rows
                              if row['file'].startswith(execution_prefixes)}
    require(bool(old_execution_inputs) and old_execution_inputs == final_execution_inputs,
            'site examples runner/manifest/input population differs from final captured source')
    require(raw(f'{examples_dir}/inputs-before.json') == raw(f'{examples_dir}/inputs-after.json'),
            'site examples scoped maps differ')
    require(examples['logSha256'] == digest(f'{examples_dir}/command.log'), 'site examples log mismatch')
    compiler = load(composition['compilerMap'])
    require(load(f'{examples_dir}/compiler-before.json') == load(f'{examples_dir}/compiler-after.json') == compiler,
            'site examples compiler maps differ from terminal compiler')
    extended = load(composition['extendedGate'])
    require(examples['binary'] == extended['binary']
            and examples['binary']['sourceBinding'] == 'built-from-recorded-inputs-in-new-target-directory',
            'site examples executable differs from selected extended gate')
    require(len(examples['command']) == 5 and examples['command'][2:]
            == ['examples:verify', '--wzi', extended['binary']['path']]
            and examples['environment']['SITE_PUBLIC'] == '0', 'site examples command/profile mismatch')
    prerequisite = load(f'{examples_dir}/extended-prerequisite-snapshot.json')
    require(prerequisite['binary'] == extended['binary'] and prerequisite['inputs'] == extended['inputs']
            and prerequisite['head'] == BASE
            and prerequisite['combinedGateSha256'] == extended['combinedGateSha256']
            and prerequisite['combinedCompilerMapSha256'] == extended['combinedCompilerMapSha256'],
            'site examples build prerequisite differs from terminal extended identity')
    return {'docsInputPaths': len(doc_names), 'docsSourceMapSha256': digest(map_name),
            'checkPassed': True, 'buildPassed': True, 'examplesPassed': True,
            'examplesInputPaths': len(example_names),
            'examplesExecutionInputsJoined': len(old_execution_inputs),
            'examplesScope': 'Earlier site/examples/scripts path-and-hash population joins final raw source; its full docs map is not relabeled as final docs.'}


def verify(folder):
    no_links(folder)
    folder = folder.resolve()
    require(folder.is_dir(), 'archive root is not a directory')
    inventory = json.loads(local(folder / 'archive.json', folder).read_bytes())
    actual = set()
    for path in folder.rglob('*'):
        local(path, folder)
        if path.is_file() and path != folder / 'archive.json':
            actual.add(path.relative_to(folder).as_posix())
    require(actual == set(inventory['files']), 'actual stored file inventory differs')
    for name, expected in inventory['files'].items():
        checked(local(folder / relative(name), folder).read_bytes(), expected, name)
    originals = json.loads((folder / 'originals.json').read_bytes())
    composition = json.loads((folder / 'composition.json').read_bytes())
    objects = {}
    records = {}
    for name, row in originals['logicalFiles'].items():
        relative(name)
        stored = str(relative(row['object']))
        require(stored == f"objects/{row['raw']['sha256']}.gz", 'unexpected object name')
        if stored not in objects:
            objects[stored] = gzip.decompress((folder / stored).read_bytes())
        records[name] = checked(objects[stored], row['raw'], name)
    require(set(objects) == {name for name in actual if name.startswith('objects/')},
            'unreferenced or missing gzip object')
    require(composition['inputsStableDuringAssembly'] is True, 'assembly did not freeze inputs')
    result = verify_gates(records, composition)
    require(result == composition['verifiedRecordJoins'], 'stored gate join summary differs')
    site_result = verify_site(records, composition)
    require(site_result == composition['verifiedSiteJoins'], 'stored site join summary differs')
    result['site'] = site_result
    result.update(logicalFiles=len(records), uniqueObjects=len(objects), storedFiles=len(actual))
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive', nargs='?', type=Path, default=Path(__file__).absolute().parent)
    print(json.dumps(verify(parser.parse_args().archive.absolute()), indent=2))

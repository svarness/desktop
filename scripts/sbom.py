"""Inventory the crates Cargo actually built for desktop and probe (Python 3.11+)."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tomllib


def inventory(messages, archive):
    built = set()
    binaries = set()
    finished = False
    for line in messages:
        event = json.loads(line)
        if event['reason'] == 'compiler-artifact':
            built.add(event['package_id'])
            if event['executable']:
                binaries.add(event['target']['name'])
        elif event['reason'] == 'build-finished':
            finished = event['success']
    if not finished or not {'desktop', 'probe'} <= binaries:
        raise ValueError('expected a complete desktop and probe build')

    rustc = subprocess.check_output(['rustc', '-vV'], text=True)
    host = next(line.split()[1] for line in rustc.splitlines() if line.startswith('host:'))
    metadata = json.loads(subprocess.check_output([
        'cargo', 'metadata', '--locked', '--offline', '--format-version', '1',
        '--filter-platform', host,
    ]))
    packages = {p['id']: p for p in metadata['packages']}
    root = metadata['resolve']['root']
    built.remove(root)
    lock = tomllib.loads(Path('Cargo.lock').read_text())
    checksums = {
        (p['name'], p['version'], p['source']): p['checksum']
        for p in lock['package'] if 'checksum' in p
    }
    components = []
    for package_id in sorted(built):
        package = packages[package_id]
        name, version, source = package['name'], package['version'], package['source']
        checksum = checksums[name, version, source]
        component = {
            'type': 'library', 'name': name, 'version': version,
            'purl': f'pkg:cargo/{name}@{version}',
            'hashes': [{'alg': 'SHA-256', 'content': checksum}],
        }
        if package['license']:
            # Cargo also accepts the legacy slash separator for alternative licences.
            component['licenses'] = [{'expression': package['license'].replace('/', ' OR ')}]
        components.append(component)

    with archive.open('rb') as file:
        digest = hashlib.file_digest(file, 'sha256').hexdigest()
    return {
        'bomFormat': 'CycloneDX', 'specVersion': '1.6', 'version': 1,
        'metadata': {'component': {
            'type': 'application', 'name': archive.name, 'version': packages[root]['version'],
            'hashes': [{'alg': 'SHA-256', 'content': digest}],
            'properties': [{'name': 'desktop:rust-host', 'value': host}],
        }},
        'components': components,
    }


if __name__ == '__main__':
    messages, archive = map(Path, sys.argv[1:])
    with messages.open(encoding='utf-8') as stream:
        json.dump(inventory(stream, archive), sys.stdout, indent=2)
    print()

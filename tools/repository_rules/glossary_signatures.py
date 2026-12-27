import json
from pathlib import Path
import subprocess
import tempfile
import tomllib


def client(terms):
    for term in terms.values():
        for path in term.get('public', []):
            yield f'pub use {path};'
    yield "pub fn check<'a>() {"
    for term in terms.values():
        for path, signature in term.get('operations', {}).items():
            yield f'    let _: {signature} = {path};'
    yield '}'


def check():
    terms = tomllib.loads(Path('tools/source_readers/glossary.toml').read_text())
    source = '\n'.join(client(terms))
    build = subprocess.check_output([
        'cargo', 'test', '--locked', '--workspace', '--no-run', '--message-format=json-render-diagnostics',
    ])
    flags = ['rustc', '--edition=2024', '--crate-type=lib', '--emit=metadata', '-']
    directories = set()
    for artifact in map(json.loads, build.splitlines()):
        if artifact['reason'] != 'compiler-artifact':
            continue
        name = artifact['target']['name']
        for path in artifact['filenames']:
            directories.add(Path(path).parent)
            if path.endswith('.rlib') and f'{name}::' in source:
                flags.extend(['--extern', f'{name}={path}'])
    for directory in sorted(directories):
        flags.extend(['-L', f'dependency={directory}'])
    with tempfile.TemporaryDirectory() as output:
        raise SystemExit(subprocess.run([*flags, '--out-dir', output], input=source, text=True).returncode)


if __name__ == '__main__':
    check()

import argparse
import contextlib
import subprocess
import tempfile
from pathlib import Path

from tools.source_readers.cargo_dependencies import layout

from . import (
    allowed_files,
    crate_dependencies,
    diagram_sources,
    display_text_location,
    glossary_terms,
    rust_source_style,
)
from .rust_files import parse


def violations(paths, glossary):
    missing = list(allowed_files.missing(paths))
    if missing:
        yield from missing
        return
    owners, workspace = layout()
    yield from allowed_files.unexpected(paths, owners)
    yield from diagram_sources.violations()
    yield from glossary_terms.violations(owners, glossary)
    files = list(allowed_files.crate_files(paths, owners))
    sources = [parse(file) for file in files if file.path.suffix == '.rs']
    yield from rust_source_style.violations(sources)
    yield from display_text_location.violations(sources)
    yield from crate_dependencies.violations(
        [file for file in files if file.path.name == 'Cargo.toml'], owners, workspace
    )


def inspect_tree(staged, glossary):
    options = [] if staged else ['--others', '--exclude-standard']
    names = subprocess.check_output(['git', 'ls-files', '-z', '--cached', *options])
    paths = set(filter(None, names.decode().split('\0')))
    if not staged:
        return list(violations(paths, glossary))
    with tempfile.TemporaryDirectory() as snapshot:
        subprocess.run(['git', 'checkout-index', '--all', f'--prefix={snapshot}/'], check=True)
        with contextlib.chdir(snapshot):
            return list(violations(paths, glossary))


parser = argparse.ArgumentParser(prog='tools.repository_rules')
parser.add_argument('--staged', action='store_true', help='check the exact Git index')
parser.add_argument('--glossary', type=Path, help='check language terms against a local glossary')
options = parser.parse_args()
errors = inspect_tree(options.staged, options.glossary and glossary_terms.defined(options.glossary))
if errors:
    raise SystemExit('\n'.join(errors))

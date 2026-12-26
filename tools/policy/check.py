import argparse
import contextlib
import json
import re
import subprocess
import tempfile
import tomllib
from pathlib import Path

import yaml

from tools.analysis.cargo import dependencies, layout
from tools.analysis.glossary import bindings, index, terms
from tools.analysis.rust import PARSER, nodes, public

ROOT = {
    'README.md',
    'AGENTS.md',
    'CLAUDE.md',
    'tools/analysis/glossary.toml',
    'tools/analysis/glossary.py',
    'tools/policy/interfaces.py',
    'LICENSE',
    'CHANGELOG.md',
    'CONTRIBUTING.md',
    'SECURITY.md',
    '.github/dependabot.yml',
    '.github/pull_request_template.md',
    *(f'.github/ISSUE_TEMPLATE/{name}.yml' for name in ('bug', 'idea', 'config')),
    '.github/workflows/release.yml',
    'tools/releases/release_notes.py',
    'tools/releases/require_changelog_entry.py',
    'tools/releases/build_macos_app.sh',
    'apps/macos/icon/Heft.icns',
    'apps/macos/icon/heft.png',
    'apps/macos/icon/heft.svg',
    'Cargo.toml',
    'Cargo.lock',
    'rust-toolchain.toml',
    '.gitignore',
    '.github/workflows/check.yml',
    '.github/workflows/performance.yml',
    'tools/performance/report.py',
    '.github/workflows/projections-pull-request.yml',
    'tools/policy/check.py',
    'tools/policy/requirements.txt',
    'tools/analysis/cargo.py',
    'tools/analysis/rust.py',
    'tools/analysis/requirements.txt',
    'skills/heft/SKILL.md',
    '.editorconfig',
    '.githooks/pre-commit',
    '.github/projections/heft-cli/projection.json',
    '.github/projections/heft-map/projection.json',
    '.github/projections/heft-worker/projection.json',
    'tools/projections/sequence.mjs',
    '.github/projections/heft-sequence/projection.json',
    'tools/projections/archify.sh',
    *(f'tools/projections/{name}.py' for name in ('model', 'map', 'boundaries', 'interfaces', 'protocol', 'domain', 'cli', 'language')),
    '.projections-bookmarks.json',
    '.github/projections/heft-interfaces/projection.json',
    '.github/projections/heft-domain/projection.json',
    '.github/projections/heft-actions/projection.json',
    '.github/projections/heft-views/projection.json',
    '.github/projections/github-actions-jobs-check/projection.json',
    *(
        f'.github/projections/{view}/{file}'
        for view in ('heft-boundaries', 'heft-protocol', 'heft-language')
        for file in ('projection.json', 'rules.yaml', 'rules.test.yaml')
    ),
}


def in_test_module(node):
    while node:
        if node.type == 'mod_item' and node.child_by_field_name('name').text == b'tests':
            attribute = node.prev_named_sibling
            return bool(attribute and re.fullmatch(rb'#\[cfg\(test\)\]', attribute.text))
        node = node.parent
    return False


def check_source(path, crate, bodies):
    root = PARSER.parse(path.read_bytes()).root_node
    if root.has_error:
        yield f'{path}: cannot parse Rust'
    for node in nodes(root):
        at = f'{path}:{node.start_point.row + 1}'
        if node.type in {'line_comment', 'block_comment'}:
            yield f'{at}: express the rule in names, types or tests instead of comments'
        if node.type in {'attribute_item', 'inner_attribute_item'} and re.search(
            rb'\b(allow|expect)\s*\(|rustfmt\s*::\s*skip', node.text
        ):
            yield f'{at}: remove the override and fix the underlying lint or run cargo fmt'
        if node.type == 'mod_item' and public(node) and crate in {'remote', 'scanner', 'lenses', 'cli'}:
            yield f'{at}: keep implementation modules private; re-export supported operations in lib.rs'
        if node.type == 'field_declaration':
            field = node.child_by_field_name('name').text
            owner = node.parent.parent.child_by_field_name('name')
            if field in {b'host_id', b'live_host_id'} or (
                field == b'id' and owner and owner.text in {b'HostProfile', b'HostInfo', b'SshEndpoint'}
            ):
                if node.child_by_field_name('type').text not in {b'HostId', b'heft_core::HostId', b'crate::HostId'}:
                    yield f'{at}: use HostId, not a display label or raw string, for Host identity'
        if node.type == 'function_item':
            body = node.child_by_field_name('body')
            tokens = tuple(n.text for n in nodes(body) if not n.child_count)
            if len(tokens) >= 80:
                if tokens in bodies:
                    yield f'{at}: same implementation as {bodies[tokens]}'
                bodies[tokens] = at
        if node.type not in {'string_literal', 'raw_string_literal'}:
            continue
        if path == Path('crates/heft-scanner/src/actions.rs'):
            if not in_test_module(node):
                yield f'{at}: return ActionReport or ActionError; render text in heft_ui::action_text'
            continue
        if crate not in {'ui', 'window', 'menubar', 'macos'} or path == Path('crates/heft-ui/src/en.rs'):
            continue
        text = re.sub(r'\{[^{}]*\}', '', node.text.decode().strip('"'))
        if re.search(r'[A-Za-z][ ,:!?…]+[A-Za-z]|[A-Za-z]…', text) or (
            re.search(
                rb'(label|button|hint_text|on_hover_text|RichText::new)\s*$',
                node.parent.parent.text.split(b'(')[0],
            )
            and re.search('[a-zA-Z]', text)
        ):
            yield f'{at}: put display copy in heft-ui/src/en.rs and use tr!(key)'


def check(paths, vocabulary):
    paths = set(paths)
    invalid = False
    for name in sorted(ROOT):
        if name not in paths or Path(name).is_symlink() or not Path(name).is_file():
            yield f'{name}: required regular project file missing'
            invalid = True
    if invalid:
        return
    if Path('.gitignore').read_text().splitlines() != ['/target/', '.DS_Store', '/.github/projections/renderers/archify/']:
        yield 'Unexpected ignore rule'
    for definition in Path('.github/projections').glob('*/projection.json'):
        extractor = json.loads(definition.read_text())['extractor']
        if isinstance(extractor, dict):
            for source in extractor['sources']:
                if not source.startswith(('tools/analysis/', 'tools/projections/')) or '..' in Path(source).parts:
                    yield f'{definition}: {source} couples review output to unrelated tools; use analysis or projections'
    owners, workspace = layout()
    for directory, owner in owners.items():
        if directory != owner.get('root'):
            yield f"{directory}: {owner['key']} belongs in {owner.get('root', 'a declared root')}"
    model = terms()
    for binding in bindings(model, index(Path('.'), owners)):
        if binding.issue:
            yield f'{binding.term} ({binding.path}): {binding.issue}'
    if vocabulary is not None:
        for term in model.keys() - vocabulary:
            yield f'{term}: no matching glossary definition'
    bodies = {}
    for name in sorted(paths - ROOT):
        path = Path(name)
        if not path.is_file() or path.is_symlink():
            yield f'{path}: expected a regular file'
            continue
        directory = '/'.join(path.parts[:2])
        owner = owners.get(directory)
        if not owner or not re.fullmatch(
            r'(?:(?:src|tests|benches|examples)/(?:[a-z0-9_]+/)*[a-z0-9_]+\.rs|Cargo\.toml)',
            '/'.join(path.parts[2:]),
        ):
            yield f'{name}: unexpected project path'
            continue
        crate = owner['key'].removeprefix('heft-')
        if path.suffix == '.rs':
            yield from check_source(path, crate, bodies)
            continue
        manifest = tomllib.loads(path.read_text())
        if not manifest.get('lints', {}).get('workspace'):
            yield f'{path}: inherit workspace lints'
        for dep in dependencies(manifest, workspace):
            if not dep.inherited:
                yield f'{path}: declare {dep.alias} in the workspace'
            if dep.package.startswith('heft-') and dep.package not in owner['imports']:
                yield f'{path}: forbidden dependency on {dep.package}; remove {dep.alias} from {dep.section}'


def inspect_tree(staged, vocabulary):
    options = [] if staged else ['--others', '--exclude-standard']
    names = subprocess.check_output(['git', 'ls-files', '-z', '--cached', *options])
    paths = set(filter(None, names.decode().split('\0')))
    if not staged:
        return list(check(paths, vocabulary))
    with tempfile.TemporaryDirectory() as snapshot:
        subprocess.run(['git', 'checkout-index', '--all', f'--prefix={snapshot}/'], check=True)
        with contextlib.chdir(snapshot):
            return list(check(paths, vocabulary))


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--staged', action='store_true', help='check the exact Git index')
    parser.add_argument('--glossary', type=Path, help='check language terms against a local glossary')
    options = parser.parse_args()
    vocabulary = None
    if options.glossary:
        definitions = yaml.safe_load(options.glossary.read_text())['terms']
        vocabulary = {entry['term'] for entry in definitions if entry.get('definition', '').strip()}
    errors = inspect_tree(options.staged, vocabulary)
    if errors:
        raise SystemExit('\n'.join(errors))

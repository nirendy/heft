# /// script
# requires-python = ">=3.11"
# dependencies = ["tree-sitter==0.27.0", "tree-sitter-rust==0.24.2"]
# ///
import re
import subprocess
import tomllib
from pathlib import Path

import tree_sitter_rust
from tree_sitter import Language, Parser

EDGES = {
    'core': set(),
    'config': set(),
    'lenses': {'core', 'config'},
    'scanner': {'core'},
    'remote': {'core', 'config', 'scanner'},
    'agent': {'core', 'scanner', 'lenses'},
    'ui': {'core'},
    'app': {'core', 'config', 'ui', 'lenses', 'scanner', 'agent', 'remote'},
}
ROOT = {'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', '.gitignore',
        '.github/workflows/check.yml', 'scripts/check.py'}
PARSER = Parser(Language(tree_sitter_rust.language()))


def nodes(node):
    yield node
    for child in node.named_children:
        yield from nodes(child)


def check_source(path, crate, bodies):
    root = PARSER.parse(path.read_bytes()).root_node
    if root.has_error:
        yield f'{path}: cannot parse Rust'
    for node in nodes(root):
        at = f'{path}:{node.start_point.row + 1}'
        if node.type in {'line_comment', 'block_comment'}:
            yield f'{at}: express the rule in names, types or tests instead of comments'
        if node.type in {'attribute_item', 'inner_attribute_item'} and re.search(
                rb'\b(allow|expect)\s*\(|rustfmt\s*::\s*skip', node.text):
            yield f'{at}: lint or format bypass'
        if node.type == 'function_item':
            body = node.child_by_field_name('body')
            tokens = tuple(n.text for n in nodes(body) if not n.child_count)
            if len(tokens) >= 80:
                if tokens in bodies:
                    yield f'{at}: same implementation as {bodies[tokens]}'
                bodies[tokens] = at
        if node.type not in {'string_literal', 'raw_string_literal'}:
            continue
        if crate not in {'ui', 'app'} or path == Path('crates/heft-ui/src/en.rs'):
            continue
        text = re.sub(r'\{[^{}]*\}', '', node.text.decode().strip('"'))
        if re.search(r'[A-Za-z][ ,:!?…]+[A-Za-z]|[A-Za-z]…', text) or (
                re.search(rb'(label|button|hint_text|on_hover_text|RichText::new)\s*$',
                          node.parent.parent.text.split(b'(')[0]) and re.search('[a-zA-Z]', text)):
            yield f'{at}: put display copy in the English catalog'


def check(paths):
    paths = set(paths)
    for missing in ROOT - paths:
        yield f'{missing}: required project file missing'
    if Path('.gitignore').read_text().splitlines() != ['/target/', '.DS_Store']:
        yield 'Unexpected ignore rule'
    bodies = {}
    for name in sorted(paths):
        path = Path(name)
        if not path.is_file() or path.is_symlink():
            yield f'{path}: expected a regular file'
            continue
        if name in ROOT:
            continue
        match = re.fullmatch(r'crates/heft-([a-z]+)/((?:src|tests)/(?:[a-z0-9_]+/)*[a-z0-9_]+\.rs|Cargo\.toml)', name)
        if not match or match[1] not in EDGES:
            yield f'{name}: unexpected project path'
            continue
        crate = match[1]
        if path.suffix == '.rs':
            yield from check_source(path, crate, bodies)
            continue
        manifest = tomllib.loads(path.read_text())
        if not manifest.get('lints', {}).get('workspace'):
            yield f'{path}: inherit workspace lints'
        for group in [manifest, *manifest.get('target', {}).values()]:
            for section in ['dependencies', 'dev-dependencies', 'build-dependencies']:
                for dep, value in group.get(section, {}).items():
                    if not isinstance(value, dict) or not value.get('workspace'):
                        yield f'{path}: declare {dep} in the workspace'
                    if dep.startswith('heft-') and dep[5:] not in EDGES[crate]:
                        yield f'{path}: forbidden dependency on {dep}'


if __name__ == '__main__':
    tracked = subprocess.check_output(['git', 'ls-files', '-z']).decode().split('\0')
    errors = list(check(filter(None, tracked)))
    if errors:
        raise SystemExit('\n'.join(errors))

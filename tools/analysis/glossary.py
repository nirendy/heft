import tomllib
from collections import defaultdict
from pathlib import Path
from typing import NamedTuple

from tree_sitter import Node

from .rust import PARSER, exports, nodes, public, signature


GLOSSARY = 'tools/analysis/glossary.toml'
TYPES = {'struct_item', 'enum_item', 'type_item'}


class Binding(NamedTuple):
    term: str
    path: str
    visibility: str
    source: str
    item: Node | None
    links: list
    required: list
    expected: str
    issue: str


def terms(root=Path('.')):
    model = tomllib.loads((root / GLOSSARY).read_text())
    seen = set()
    if not model:
        raise SystemExit(f'{GLOSSARY}: expected glossary terms')
    for term, spec in model.items():
        paths = [*spec.get('public', []), *spec.get('internal', []), *spec.get('operations', {})]
        if not paths or set(spec) - {'public', 'internal', 'operations', 'contains'}:
            raise SystemExit(f'{term}: expected public types, internal declarations or operations')
        for path in paths:
            if path in seen:
                raise SystemExit(f'{term}: duplicate binding {path}')
            seen.add(path)
    return model


def index(root, owners):
    declarations = defaultdict(list)
    exposed = {}
    methods = defaultdict(list)
    globs = set()

    def visit(source, module, visible):
        tree = PARSER.parse((root / source).read_bytes())
        if tree.root_node.has_error:
            raise SystemExit(f'{source}: cannot parse Rust')
        for item in tree.root_node.named_children:
            exported = visible and public(item)
            if item.type == 'use_declaration' and exported:
                for name, origin, _ in exports(item.child_by_field_name('argument')):
                    base = module.split('::')[0] if origin.startswith('crate::') else module
                    origin = origin.removeprefix('crate::').removeprefix('self::')
                    if name == '*':
                        globs.add(f'{base}::{origin}'.removesuffix('::*'))
                    else:
                        exposed[f'{module}::{name}'] = f'{base}::{origin}'
            if item.type == 'impl_item' and not item.child_by_field_name('trait'):
                owner = signature(item.child_by_field_name('type')).split('<')[0]
                for method in item.child_by_field_name('body').named_children:
                    if method.type == 'function_item' and public(method):
                        key = (module.split('::')[0], owner, method.child_by_field_name('name').text.decode())
                        methods[key].append((source, method))
            ident = item.child_by_field_name('name')
            if not ident:
                continue
            name = ident.text.decode()
            path = f'{module}::{name}'
            body = item.child_by_field_name('body')
            if item.type == 'mod_item' and not body:
                base = Path(source)
                directory = base.parent if base.name in ('lib.rs', 'mod.rs') else base.with_suffix('')
                for child in (directory / f'{name}.rs', directory / name / 'mod.rs'):
                    if (root / child).is_file():
                        visit(str(child), path, exported)
            if item.type in TYPES | {'trait_item', 'function_item'}:
                declarations[path].append((source, item))
                if exported:
                    exposed[path] = path
            if body and item.type in {'struct_item', 'trait_item'}:
                for member in body.named_children:
                    field = member.child_by_field_name('name')
                    if field:
                        declarations[f'{path}::{field.text.decode()}'].append((source, member))

    for directory, row in owners.items():
        source = f'{directory}/src/lib.rs'
        if (root / source).is_file():
            visit(source, row['key'].replace('-', '_'), True)
    return declarations, exposed, methods, globs


def resolve(index, path, internal):
    declarations, exposed, methods, globs = index
    parent, _, name = path.rpartition('::')
    if internal:
        origin = parent if declarations[path] and declarations[path][0][1].type == 'field_declaration' else path
        module = origin.rpartition('::')[0]
        if origin in exposed.values() or (module in globs and any(public(n) for _, n in declarations[origin])):
            return [], 'keep this implementation private'
        return declarations[path], ''
    if path in exposed:
        return declarations[exposed[path]], ''
    if parent in exposed:
        target = exposed[parent]
        owner = target.split('::')[-1]
        return declarations[f'{target}::{name}'] or methods[parent.split('::')[0], owner, name], ''
    return [], 'restore the public path or change the contract'


def references(item, types):
    parts = [('takes', 'parameters'), ('returns', 'return_type')]
    if item.type in TYPES:
        parts = [('contains', 'type' if item.type == 'type_item' else 'body')]
    for role, part in parts:
        node = item.child_by_field_name(part)
        if node:
            for name in sorted({signature(n) for n in nodes(node) if n.type == 'type_identifier'} & types.keys()):
                yield role, name


def operation_issue(item, path, expected, types, links):
    if item.type not in {'function_item', 'function_signature_item'}:
        return 'expected a callable operation'
    receiver = path.split('::')[-2]
    parameters = item.child_by_field_name('parameters')
    if receiver in types and any(n.type == 'self_parameter' for n in parameters.named_children):
        links.append(('takes', receiver))
    tree = PARSER.parse(f'type Expected = {expected};'.encode())
    alias = tree.root_node.named_children[0].child_by_field_name('type')
    if tree.root_node.has_error or not alias or alias.type != 'function_type':
        return f'invalid function signature {expected}'
    if set(links) != set(references(alias, types)):
        return f'expected {expected}'
    return ''


def bindings(model, index):
    types = {}
    for term, spec in model.items():
        for path in spec.get('public', []):
            name = path.split('::')[-1]
            if name in types:
                raise SystemExit(f'{term}: ambiguous domain type {name}')
            types[name] = term
    for term, spec in model.items():
        pending = dict(spec.get('contains', {}))
        for kind in ('public', 'internal', 'operations'):
            for path in spec.get(kind, []):
                internal = kind == 'internal'
                visibility = 'internal' if internal else 'public'
                found, issue = resolve(index, path, internal)
                required = pending.pop(path.split('::')[-1], [])
                expected = spec.get('operations', {}).get(path, '')
                if len(found) != 1:
                    issue = issue or f'expected one declaration, found {len(found)}'
                    yield Binding(term, path, visibility, GLOSSARY, None, [], required, expected, issue)
                    continue
                source, item = found[0]
                links = list(references(item, types))
                missing = set(required) - {name for role, name in links if role == 'contains'}
                if missing:
                    issue = f'missing fields referencing {sorted(missing)}'
                elif kind == 'operations':
                    issue = operation_issue(item, path, expected, types, links)
                elif kind == 'public' and item.type not in TYPES:
                    issue = 'expected a public type'
                targets = [(role, name, types[name]) for role, name in links]
                yield Binding(term, path, visibility, source, item, targets, required, expected, issue)
        if pending:
            raise SystemExit(f'{term}: unknown binding for required fields {sorted(pending)}')

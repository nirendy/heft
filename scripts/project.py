import tomllib
from pathlib import Path

from check import PARSER, dependencies
from projections import fail, request, result


def boundaries():
    if not request.subject_exists('Cargo.toml'):
        return result(schema='architecture/v0')
    workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']
    crates = {}
    edges = []
    files = set(request.files())
    for directory in workspace['members']:
        source = f'{directory}/Cargo.toml'
        if source not in files or (ROOT / source).is_symlink():
            fail(f'{source}: expected a workspace manifest')
        manifest = tomllib.loads((ROOT / source).read_text())
        name = manifest['package']['name']
        if not name.startswith('heft-') or directory != f'crates/{name}':
            fail(f'{source}: unknown workspace member {name}')
        evidence = [{'kind': 'file', 'source': source}]
        crates[name] = {'kind': 'crate', 'label': name, 'data': {'name': name}, 'evidence': evidence}
        for dep in dependencies(manifest, workspace['dependencies']):
            if dep.package.startswith('heft-'):
                edges.append(
                    {
                        'id': f'{name}:{dep.section}:{dep.target}:{dep.package}:{dep.alias}',
                        'kind': 'depends-on',
                        'from': name,
                        'to': dep.package,
                        'evidence': evidence,
                        'data': {'section': dep.section, 'target': dep.target, 'alias': dep.alias},
                    }
                )
    result(schema='architecture/v0', entities=crates, relationships=edges)


def protocol():
    if not request.subject_exists('Cargo.toml'):
        return result(schema='api/v0')
    declarations = []
    contains = []
    files = set(request.files())
    for module in ('protocol', 'action', 'safety'):
        source = f'crates/heft-core/src/{module}.rs'
        if source not in files:
            continue
        tree = PARSER.parse((ROOT / source).read_bytes())
        if tree.root_node.has_error:
            fail(f'{source}: cannot parse Rust')
        for item in tree.root_node.named_children:
            if item.type not in ('enum_item', 'struct_item', 'type_item', 'const_item'):
                continue
            if not any(n.type == 'visibility_modifier' and n.text == b'pub' for n in item.children):
                continue
            name = identifier(item)
            if item.type != 'enum_item':
                declarations.append(declaration(source, item, name, 'type', signature(item)))
                continue
            declarations.append(declaration(source, item, name, 'enum', f'pub enum {name}'))
            for variant in item.child_by_field_name('body').named_children:
                if variant.type == 'enum_variant':
                    key = f'{name}::{identifier(variant)}'
                    declarations.append(declaration(source, variant, key, 'member', signature(variant)))
                    contains.append({'id': f'owns:{key}', 'kind': 'contains', 'from': name, 'to': key})
    if not any(d['id'] == 'AgentEvent' and d['kind'] == 'enum' for d in declarations):
        fail('Expected AgentEvent in the public agent protocol')
    result(schema='api/v0', entities=declarations, relationships=contains)


def identifier(item):
    return item.child_by_field_name('name').text.decode()


def rust_type(item):
    return ''.join(item.child_by_field_name('type').text.decode().split())


def signature(item):
    return ' '.join(item.text.decode().split()).replace(', }', ' }')


def declaration(source, item, key, kind, signature):
    data = {'name': identifier(item), 'signature': signature}
    body = item.child_by_field_name('body')
    if body and body.type == 'field_declaration_list':
        data['fields'] = {
            identifier(field): rust_type(field)
            for field in body.named_children
            if field.type == 'field_declaration'
        }
    if item.type == 'type_item':
        data['alias'] = rust_type(item)
    return {
        'id': key,
        'kind': kind,
        'label': identifier(item),
        'data': data,
        'evidence': [{'kind': 'file', 'source': source, 'location': {'line': item.start_point.row + 1}}],
    }


ROOT = Path(request.root)
{'heft-boundaries': boundaries, 'heft-protocol': protocol}[request.id]()

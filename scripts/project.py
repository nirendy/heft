import tomllib
from pathlib import Path

from check import PARSER, dependencies, nodes, public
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
        for item in rust_items(source):
            if item.type not in ('enum_item', 'struct_item', 'type_item', 'const_item'):
                continue
            if not public(item):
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
        'evidence': evidence(source, item),
    }


def rust_items(source):
    tree = PARSER.parse((ROOT / source).read_bytes())
    if tree.root_node.has_error:
        fail(f'{source}: cannot parse Rust')
    return tree.root_node.named_children


def entry_points(item):
    if item.type == 'use_declaration':
        arg = item.child_by_field_name('argument')
        group = arg.child_by_field_name('list')
        if group:
            prefix = arg.child_by_field_name('path').text.decode()
            for member in group.named_children:
                yield member.text.decode(), f'pub use {prefix}::{member.text.decode()};'
        else:
            yield arg.text.decode().split('::')[-1], signature(item)
    elif item.child_by_field_name('name'):
        body = item.child_by_field_name('body')
        header = item.text if not body else item.text[:body.start_byte - item.start_byte]
        yield identifier(item), ' '.join(header.decode().split())


def interfaces():
    entries = []
    for source in sorted(request.files()):
        if not source.startswith('crates/') or not source.endswith('/src/lib.rs'):
            continue
        crate = source.split('/')[1]
        for item in rust_items(source):
            if not public(item):
                continue
            for name, header in entry_points(item):
                key = f'{crate}::{name}'
                entries.append({
                    'id': key, 'label': key, 'kind': 'function' if item.type == 'function_item' else 'type',
                    'data': {'name': key, 'signature': header, 'form': item.type},
                    'evidence': evidence(source, item),
                })
    result(schema='api/v0', entities=entries)


DOMAIN = {
    'HostId', 'HostProfile', 'HostKind', 'HostInfo', 'HostRuntimeState', 'TelemetrySnapshot',
    'HostSnapshot', 'SnapshotMeta', 'ScanState', 'Evidence', 'RunningScan', 'ScanProgress', 'DiskTree',
    'WorkerCommand', 'WorkerEvent', 'AuthorizedAction', 'Action', 'ActionOutcome', 'ActionReport',
    'ActionError', 'ProcessTarget', 'RemovalMode', 'LensConfig', 'DimensionDef', 'DimensionPolicy',
    'LensRoute', 'LensViewDef', 'DeriveRule', 'PathFailure', 'CollectorItem',
}


def domain():
    models = {}
    for source in sorted(request.files()):
        if not source.startswith('crates/') or '/src/' not in source or not source.endswith('.rs'):
            continue
        for item in rust_items(source):
            if item.type not in {'enum_item', 'struct_item', 'type_item'} or identifier(item) not in DOMAIN:
                continue
            name = identifier(item)
            if name in models:
                fail(f'{source}: ambiguous domain type {name}')
            models[name] = (source, item)
    entities = {}
    edges = []
    for name, (source, item) in models.items():
        entities[name] = {
            'label': name, 'kind': item.type.removesuffix('_item'), 'evidence': evidence(source, item),
            'data': {'owner': source.split('/')[1]},
        }
        body = item.child_by_field_name('body') or item.child_by_field_name('type')
        if not body:
            continue
        if item.type == 'enum_item':
            entities[name]['data']['variants'] = [
                identifier(child) for child in body.named_children if child.type == 'enum_variant'
            ]
        fields = {}
        for node in nodes(body):
            if node.type != 'type_identifier' or node.text.decode() not in models:
                continue
            target = node.text.decode()
            if name == target:
                continue
            field = node
            while field != body and field.type not in {'field_declaration', 'enum_variant'}:
                field = field.parent
            role = identifier(field) if field != body else target
            if field.type == 'field_declaration' and field.parent.parent.type == 'enum_variant':
                role = f'{identifier(field.parent.parent)}::{role}'
            fields.setdefault((role, target), (node, field))
        for (role, target), (node, field) in fields.items():
            edges.append({
                'id': f'{name}:{role}:{target}', 'kind': 'references', 'from': name, 'to': target,
                'data': {'field': role, 'type': rust_type(field) if field.type == 'field_declaration' else signature(field)}, 'evidence': evidence(source, node),
            })
    result(schema='architecture/v0', entities=entities, relationships=edges)


def evidence(source, item):
    return [{'kind': 'file', 'source': source, 'location': {'line': item.start_point.row + 1}}]


ROOT = Path(request.root)
{
    'heft-boundaries': boundaries,
    'heft-protocol': protocol,
    'heft-interfaces': interfaces,
    'heft-domain': domain,
}[request.id]()

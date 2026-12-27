from tools.source_readers.rust_syntax import nodes, public
from .type_cards import evidence, identifier, rust_items, rust_type, signature
from projections import fail, request, result


COMMAND = request.inputs['command']
EVENT = request.inputs['event']
HANDLER = request.inputs['handler']
SENDER = request.inputs['sender']


def protocol():
    if not request.subject_exists('Cargo.toml'):
        return result(schema='architecture/v0')
    entities = {}
    links = {}
    handled = set()
    for source in sorted(request.files()):
        if not source.endswith('.rs'):
            continue
        for item in rust_items(source):
            if item.type == 'function_item' and identifier(item) == HANDLER:
                handled.update(dispatch(source, item, links))
            elif item.type == 'enum_item' and identifier(item) in {COMMAND, EVENT} and public(item):
                channel(source, item, entities, links)
            elif source in CONTRACTS and item.type in {'enum_item', 'struct_item', 'type_item', 'const_item'} and public(item):
                entities[identifier(item)] = payload(source, item, 'contract')
    for name in (COMMAND, EVENT):
        if name not in entities:
            fail(f'Expected a public {name} enum')
    for key, entity in entities.items():
        if entity['kind'] == 'request' and key not in handled:
            fail(f'No direct match arm found for {key} in {HANDLER}')
        for target in entity['data'].get('types', []):
            if target in entities and target != key:
                links[f'{key}:{target}'] = {'kind': 'payload', 'from': key, 'to': target}
    result(entities, links, schema='architecture/v0')


CONTRACTS = {f'crates/heft-core/src/{name}.rs' for name in ('protocol', 'action', 'safety')}


def channel(source, item, entities, links):
    name = identifier(item)
    entities[name] = {'kind': 'module', 'label': name, 'data': {'name': name}, 'evidence': evidence(source, item)}
    for variant in item.child_by_field_name('body').named_children:
        if variant.type == 'enum_variant':
            member = f'{name}::{identifier(variant)}'
            kind = 'request' if name == COMMAND else 'event'
            entities[member] = payload(source, variant, kind)
            links[f'owns:{member}'] = {'kind': 'contains', 'from': name, 'to': member}


def payload(source, item, kind):
    name = identifier(item)
    data = {'signature': signature(item)}
    body = item.child_by_field_name('body') or item.child_by_field_name('type')
    if body:
        data['types'] = sorted({n.text.decode() for n in nodes(body) if n.type == 'type_identifier'})
        if body.type == 'field_declaration_list':
            data['fields'] = {identifier(f): rust_type(f) for f in body.named_children if f.type == 'field_declaration'}
    if item.type == 'type_item':
        data['alias'] = rust_type(item)
    return {'kind': kind, 'label': name, 'data': data, 'evidence': evidence(source, item)}


def dispatch(source, handler, links):
    for arm in nodes(handler):
        if arm.type != 'match_arm':
            continue
        pattern = arm.child_by_field_name('pattern')
        requests = set(variants(pattern, COMMAND))
        if not requests:
            continue
        yield from requests
        for call in nodes(arm.child_by_field_name('value')):
            if call.type != 'call_expression' or call.child_by_field_name('function').text.split(b'.')[-1] != SENDER.encode():
                continue
            for event in variants(call.child_by_field_name('arguments'), EVENT):
                for key in requests:
                    links[f'{key}->{event}'] = {
                        'kind': 'emits', 'from': key, 'to': event, 'evidence': evidence(source, call),
                    }


def variants(expression, owner):
    for node in nodes(expression):
        if node.type in {'scoped_identifier', 'scoped_type_identifier'} and node.text.startswith(f'{owner}::'.encode()):
            yield node.text.decode()


protocol()

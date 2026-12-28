from tools.source_readers.rust_syntax import nodes
from .type_cards import Cards, identifier, rust_items, signature
from projections import request

DOMAIN = set(request.inputs['types'])


def domain():
    cards = Cards()
    models = {}
    for source in sorted(request.files()):
        if not source.startswith(('apps/', 'crates/')) or '/src/' not in source or not source.endswith('.rs'):
            continue
        for item in rust_items(source):
            if item.type not in {'enum_item', 'struct_item', 'type_item'}:
                continue
            name = identifier(item)
            if name in DOMAIN:
                cards.card(name, source, item)
                models[name] = source, item
    for name, (source, item) in models.items():
        for role, payload, field in members(item):
            cards.row(name, role, signature(payload) if payload else 'unit', source, field)
            if payload:
                for node in nodes(payload):
                    if node.type == 'type_identifier':
                        target = node.text.decode()
                        if target != name and target in models:
                            cards.reference(name, role, target)
    cards.emit()


def members(item):
    if item.type == 'type_item':
        yield 'alias', item.child_by_field_name('type'), item
        return
    body = item.child_by_field_name('body')
    if not body:
        return
    for index, field in enumerate(body.children_by_field_name('type')):
        yield str(index), field, field
    for field in body.named_children:
        if field.type == 'field_declaration':
            yield identifier(field), field.child_by_field_name('type'), field
        elif field.type == 'enum_variant':
            yield identifier(field), field.child_by_field_name('body'), field


domain()

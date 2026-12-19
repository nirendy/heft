from tools.analysis.rust import public
from .model import Cards, identifier, rust_items, signature
from projections import request


def interfaces():
    cards = Cards()
    for source in sorted(request.files()):
        if not source.startswith('crates/') or not source.endswith('/src/lib.rs'):
            continue
        crate = source.split('/')[1]
        items = [item for item in rust_items(source) if public(item)]
        if not items:
            continue
        cards.card(crate, source, items[0])
        for item in items:
            if item.type == 'use_declaration':
                for name, origin, node in exports(item.child_by_field_name('argument')):
                    cards.row(crate, name, f'from {origin}', source, node)
            elif item.child_by_field_name('name'):
                body = item.child_by_field_name('body')
                header = item.text if not body else item.text[:body.start_byte - item.start_byte]
                kind = item.type.removesuffix('_item')
                cards.row(crate, identifier(item), kind, source, item, signature=' '.join(header.decode().split()))
    cards.emit()


def exports(node, prefix=''):
    group = node.child_by_field_name('list')
    if group:
        module = node.child_by_field_name('path')
        yield from exports(group, prefix + (signature(module) + '::' if module else ''))
    elif node.type == 'use_list':
        for child in node.named_children:
            yield from exports(child, prefix)
    else:
        path, _, alias = signature(node).partition(' as ')
        module, _, name = (prefix + path).rpartition('::')
        yield alias or name, prefix + path if alias else module, node


interfaces()

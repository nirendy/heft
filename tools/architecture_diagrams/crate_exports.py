from tools.source_readers.rust_syntax import exports, public
from .type_cards import Cards, identifier, rust_items
from projections import request


def interfaces():
    cards = Cards()
    files = set(request.files())
    for source in sorted(files):
        if source.startswith('crates/') and source.endswith('/src/lib.rs'):
            module(cards, files, source.split('/')[1], source)
    cards.emit()


def module(cards, files, path, source):
    items = [item for item in rust_items(source) if public(item)]
    if not items:
        return False
    cards.card(path, source, items[0])
    for item in items:
        if item.type == 'use_declaration':
            for name, origin, node in exports(item.child_by_field_name('argument')):
                if name == origin.split('::')[-1]:
                    origin = origin.rpartition('::')[0]
                cards.row(path, name, f'from {origin}', source, node)
        elif item.child_by_field_name('name'):
            name = identifier(item)
            body = item.child_by_field_name('body')
            header = item.text if not body else item.text[:body.start_byte - item.start_byte]
            kind = item.type.removesuffix('_item')
            cards.row(path, name, kind, source, item, signature=' '.join(header.decode().split()))
            if kind == 'mod' and not body:
                crate, *modules = path.split('/')
                directory = '/'.join([crate, 'src', *modules])
                base = f'crates/{directory}/{name}'
                child = f'{path}/{name}'
                for candidate in (f'{base}.rs', f'{base}/mod.rs'):
                    if candidate in files and module(cards, files, child, candidate):
                        cards.reference(path, name, child)
                        break
    return True


interfaces()

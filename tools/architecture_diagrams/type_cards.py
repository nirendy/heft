from pathlib import Path

from tools.source_readers.rust_syntax import PARSER
from projections import fail, request, result

ROOT = Path(request.root)


def identifier(item):
    return item.child_by_field_name('name').text.decode()


def rust_type(item):
    return ''.join(item.child_by_field_name('type').text.decode().split())


def signature(item):
    return ' '.join(item.text.decode().split()).replace(', }', ' }')


def rust_items(source):
    tree = PARSER.parse((ROOT / source).read_bytes())
    if tree.root_node.has_error:
        fail(f'{source}: cannot parse Rust')
    return tree.root_node.named_children


def evidence(source, item):
    return [{'kind': 'file', 'source': source, 'location': {'line': item.start_point.row + 1}}]


class Cards:
    def __init__(self):
        self.cards = {}
        self.links = {}

    def card(self, name, source, item, **facts):
        if name in self.cards:
            fail(f'{source}: ambiguous card {name}')
        self.cards[name] = {'kind': 'table', 'label': name, 'evidence': evidence(source, item)}
        if facts:
            self.cards[name]['data'] = facts

    def row(self, card, name, value, source, item, **details):
        key = f'{card}::{name}'
        if key in self.cards:
            fail(f'{source}: duplicate {key}')
        self.cards[key] = {
            'kind': 'column', 'label': name, 'data': {'type': value, **details},
            'evidence': evidence(source, item),
        }
        self.links[f"contains:{key}"] = {'kind': 'contains', 'from': card, 'to': key}

    def reference(self, card, row, target):
        self.links[f'{card}::{row}->{target}'] = {
            'kind': 'relation', 'from': card, 'to': target, 'data': {'columns': [row]},
        }

    def emit(self):
        result(self.cards, self.links, schema='database/v0')

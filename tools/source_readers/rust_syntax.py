import tree_sitter_rust
from tree_sitter import Language, Parser

PARSER = Parser(Language(tree_sitter_rust.language()))


def nodes(node):
    yield node
    for child in node.named_children:
        yield from nodes(child)


def public(item):
    return any(n.type == 'visibility_modifier' and n.text == b'pub' for n in item.children)


def signature(item):
    return ' '.join(item.text.decode().split()).replace(', }', ' }')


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
        yield alias or path.split('::')[-1], prefix + path, node

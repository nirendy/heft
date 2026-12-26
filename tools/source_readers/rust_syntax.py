import tree_sitter_rust
from tree_sitter import Language, Parser

PARSER = Parser(Language(tree_sitter_rust.language()))


def nodes(node):
    yield node
    for child in node.named_children:
        yield from nodes(child)


def public(item):
    return any(n.type == 'visibility_modifier' and n.text == b'pub' for n in item.children)

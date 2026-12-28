import re
from pathlib import Path
from typing import NamedTuple

from tools.source_readers.rust_syntax import PARSER


class RustFile(NamedTuple):
    path: Path
    crate: str
    root: object


def parse(file):
    return RustFile(file.path, file.crate, PARSER.parse(file.path.read_bytes()).root_node)


def location(file, node):
    return f'{file.path}:{node.start_point.row + 1}'


def in_test_module(node):
    while node:
        if node.type == 'mod_item' and node.child_by_field_name('name').text == b'tests':
            attribute = node.prev_named_sibling
            return bool(attribute and re.fullmatch(rb'#\[cfg\(test\)\]', attribute.text))
        node = node.parent
    return False

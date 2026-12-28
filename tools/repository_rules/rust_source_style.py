import re

from tools.source_readers.rust_syntax import nodes, public

from .rust_files import location

PRIVATE_MODULES = {'remote', 'scanner', 'lenses', 'cli'}
HOST_ID_FIELDS = {b'host_id', b'live_host_id'}
HOST_TYPES = {b'HostProfile', b'HostInfo', b'SshEndpoint'}
HOST_ID = {b'HostId', b'heft_core::HostId', b'crate::HostId'}
COPIED_BODY_TOKENS = 80


def violations(files):
    bodies = {}
    for file in files:
        if file.root.has_error:
            yield f'{file.path}: cannot parse Rust'
        for node in nodes(file.root):
            at = location(file, node)
            if node.type in {'line_comment', 'block_comment'}:
                yield f'{at}: express the rule in names, types or tests instead of comments'
            if overrides_lint(node):
                yield f'{at}: remove the override and fix the underlying lint or run cargo fmt'
            if node.type == 'mod_item' and public(node) and file.crate in PRIVATE_MODULES:
                yield f'{at}: keep implementation modules private; re-export supported operations in lib.rs'
            if names_host(node) and node.child_by_field_name('type').text not in HOST_ID:
                yield f'{at}: use HostId, not a display label or raw string, for Host identity'
            if node.type == 'function_item':
                tokens = tuple(n.text for n in nodes(node.child_by_field_name('body')) if not n.child_count)
                if len(tokens) >= COPIED_BODY_TOKENS:
                    if tokens in bodies:
                        yield f'{at}: same implementation as {bodies[tokens]}'
                    bodies[tokens] = at


def overrides_lint(node):
    return node.type in {'attribute_item', 'inner_attribute_item'} and re.search(
        rb'\b(allow|expect)\s*\(|rustfmt\s*::\s*skip', node.text
    )


def names_host(node):
    if node.type != 'field_declaration':
        return False
    field = node.child_by_field_name('name').text
    owner = node.parent.parent.child_by_field_name('name')
    return field in HOST_ID_FIELDS or (field == b'id' and owner and owner.text in HOST_TYPES)

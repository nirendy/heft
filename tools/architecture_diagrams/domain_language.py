from collections import defaultdict

from projections import fail, request, result
from tools.source_readers.rust_syntax import nodes
from .type_cards import Cards, evidence, identifier, rust_items, signature


TYPES = {'struct_item', 'enum_item', 'type_item'}


def language():
    if not request.subject_exists('Cargo.toml'):
        return result(schema='database/v0')
    groups = request.inputs['groups']
    index = declarations()
    seen = set()
    owners = {}
    references = defaultdict(set)
    cards = Cards()
    for group, terms in groups.items():
        for term, symbols in terms.items():
            if term in seen or not symbols:
                fail(f'{term}: define one term with at least one Rust binding')
            seen.add(term)
            bindings = [resolve(index, key, term) for key in symbols]
            source, item = bindings[0]
            if group not in cards.cards:
                cards.card(group, source, item)
            anchors = []
            for key, (file, node) in zip(symbols, bindings, strict=True):
                if node.type in TYPES:
                    name = identifier(node)
                    if name in owners:
                        fail(f'{key}: ambiguous type, already bound in {owners[name]}')
                    owners[name] = group
                anchors.append({'symbol': key, 'declaration': contract(node)})
                references[group, term].update(type_names(node))
            cards.row(group, term, display(symbols[0], item), source, item, bindings=anchors)
            cards.cards[f'{group}::{term}']['evidence'] = [
                entry for file, declaration in bindings for entry in evidence(file, declaration)
            ]
    for (group, term), names in references.items():
        for target in sorted({owners[name] for name in names if name in owners} - {group}):
            cards.reference(group, term, target)
    cards.emit()


def declarations():
    index = defaultdict(list)
    for source in sorted(request.files()):
        if not source.startswith(('apps/', 'crates/')) or '/src/' not in source or not source.endswith('.rs'):
            continue
        crate = source.split('/')[1]
        for item in rust_items(source):
            if item.type in TYPES or item.type == 'function_item':
                index[f'{crate}::{identifier(item)}'].append((source, item))
            if item.type not in {'struct_item', 'impl_item', 'trait_item'}:
                continue
            if item.type == 'impl_item' and item.child_by_field_name('trait'):
                continue
            body = item.child_by_field_name('body')
            if not body:
                continue
            owner = signature(item.child_by_field_name('type')).split('<')[0] if item.type == 'impl_item' else identifier(item)
            for member in body.named_children:
                if member.type in {'function_item', 'function_signature_item', 'field_declaration'}:
                    index[f'{crate}::{owner}::{identifier(member)}'].append((source, member))
    return index


def resolve(index, key, term):
    matches = index.get(key, [])
    if len(matches) != 1:
        fail(f'{term}: expected one declaration of {key}, found {len(matches)}. Check the owner or rename the binding.')
    return matches[0]


def display(key, item):
    if item.type == 'field_declaration':
        return f'{identifier(item)}: {signature(item.child_by_field_name("type"))}'
    return key.split('::', 1)[1]


def contract(item):
    body = item.child_by_field_name('body')
    if item.type in TYPES or not body:
        return signature(item)
    return ' '.join(item.text[:body.start_byte - item.start_byte].decode().split())


def type_names(item):
    body = item.child_by_field_name('body')
    for child in item.named_children:
        if child == body and item.type not in TYPES:
            continue
        for node in nodes(child):
            if node.type == 'type_identifier':
                yield signature(node)


language()

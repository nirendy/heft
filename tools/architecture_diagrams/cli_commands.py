import re

from projections import fail, request
from .type_cards import Cards, identifier, rust_items, rust_type, signature


def kebab(name):
    return re.sub(r'(?<!^)(?=[A-Z])', '-', name).replace('_', '-').lower()


def attributes(item):
    attrs = {}
    node = item.prev_named_sibling
    while node and node.type == 'attribute_item':
        attr = node.named_children[0]
        args = attr.child_by_field_name('arguments')
        if args and attr.named_children[0].text in (b'arg', b'command'):
            parts = []
            for token in args.children[1:]:
                if token.type not in (',', ')'):
                    parts.append(signature(token))
                elif parts:
                    key, _, value = ' '.join(parts).partition(' = ')
                    attrs[key] = value.strip('"')
                    parts.clear()
        node = node.prev_named_sibling
    return attrs


def definitions():
    types = {}
    for source in sorted(request.files()):
        if not source.startswith('crates/heft-cli/src/') or not source.endswith('.rs'):
            continue
        for item in rust_items(source):
            if item.type in ('struct_item', 'enum_item'):
                types.setdefault(identifier(item), []).append((source, item))
    return types


def resolve(name):
    matches = types.get(name.split('::')[-1], [])
    if len(matches) != 1:
        fail(f'Expected one CLI declaration for {name}, got {len(matches)}')
    return matches[0]


def argument(path, source, field, attrs):
    name = identifier(field)
    ty = rust_type(field)
    inner = re.sub(r'^(?:Option|Vec)<(.+)>$', r'\1', ty)
    if 'value_enum' in attrs:
        _, enum = resolve(inner)
        inner = ' | '.join(kebab(identifier(v)) for v in enum.child_by_field_name('body').named_children
                           if v.type == 'enum_variant')
    value = 'flag' if inner == 'bool' else inner
    policy = occurrence(ty, inner, attrs)
    role = 'option' if 'long' in attrs else 'positional'
    label = '--' + (attrs['long'] or kebab(name)) if 'long' in attrs else f'<{name}>'
    cards.row(path, label, value, source, field, role=role, occurrence=policy, **attrs)


def occurrence(ty, inner, attrs):
    default = attrs.get('default_value', attrs.get('default_value_t'))
    if default is not None:
        name = kebab(default.split('::')[-1].strip()) if '::' in default else default
        return {'kind': 'default', 'value': name}
    if ty.startswith('Vec<'):
        return {'kind': 'repeatable'}
    if 'required_unless_present' in attrs:
        return {'kind': 'unless', 'option': '--' + kebab(attrs['required_unless_present'])}
    if ty.startswith('Option<'):
        return {'kind': 'optional'}
    return {'kind': 'flag' if inner == 'bool' else 'required'}


def command(path, source, item):
    cards.card(path, source, item, role='command')
    body = item.child_by_field_name('body')
    if body is None:
        return
    if body.type == 'ordered_field_declaration_list':
        source, args = resolve(rust_type(body))
        body = args.child_by_field_name('body')
    fields(path, source, body)


def fields(path, source, body):
    for field in body.named_children:
        if field.type != 'field_declaration':
            continue
        attrs = attributes(field)
        if 'flatten' in attrs:
            shared_source, shared = resolve(rust_type(field))
            fields(path, shared_source, shared.child_by_field_name('body'))
            continue
        if 'subcommand' not in attrs:
            argument(path, source, field, attrs)
            continue
        child_source, enum = resolve(rust_type(field).removeprefix('Option<').removesuffix('>'))
        for child in enum.child_by_field_name('body').named_children:
            if child.type != 'enum_variant':
                continue
            options = attributes(child)
            name = options.get('name', kebab(identifier(child)))
            target = f'{path} {name}'
            cards.row(path, name, options.get('about', 'subcommand'), child_source, child, role='subcommand')
            cards.reference(path, name, target)
            command(target, child_source, child)


types = definitions()
cards = Cards()
command('heft-agent', *resolve('Cli'))
cards.emit()

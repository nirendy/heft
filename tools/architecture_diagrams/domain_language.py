from projections import request, result
from tools.source_readers.cargo_dependencies import layout
from tools.source_readers.glossary import GLOSSARY, TYPES, bindings, index, terms
from .type_cards import Cards, ROOT, signature


def language():
    if not request.subject_exists(GLOSSARY):
        return result(schema='database/v0')
    owners, _ = layout(ROOT)
    model = terms(ROOT)
    cards = Cards()
    for binding in bindings(model, index(ROOT, owners)):
        term = binding.term
        if term not in cards.cards:
            cards.card(term, binding.source, binding.item)
        crate, *_, name = binding.path.split('::')
        label = f"{crate.removeprefix('heft_')}.{name}"
        parts = [f'{role} {name}' for role, name, _ in binding.links]
        summary = binding.issue or ' · '.join([binding.visibility, *parts])
        cards.row(
            term, label, summary, binding.source, binding.item, path=binding.path, visibility=binding.visibility,
            expected=binding.expected, required=binding.required, declaration=contract(binding.item), issue=binding.issue,
        )
        for _, _, target in binding.links:
            if target != term:
                cards.reference(term, label, target)
    cards.emit()


def contract(item):
    if not item:
        return ''
    body = item.child_by_field_name('body')
    if item.type in TYPES or not body:
        return signature(item)
    return ' '.join(item.text[:body.start_byte - item.start_byte].decode().split())


language()

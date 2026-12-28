from pathlib import Path

import yaml

from tools.source_readers.glossary import bindings, index, terms


def defined(glossary):
    entries = yaml.safe_load(glossary.read_text())['terms']
    return {entry['term'] for entry in entries if entry.get('definition', '').strip()}


def violations(owners, glossary):
    model = terms()
    for binding in bindings(model, index(Path('.'), owners)):
        if binding.issue:
            yield f'{binding.term} ({binding.path}): {binding.issue}'
    if glossary is not None:
        for term in model.keys() - glossary:
            yield f'{term}: no matching glossary definition'

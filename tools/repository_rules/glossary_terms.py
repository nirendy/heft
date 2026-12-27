import json
from pathlib import Path

import yaml

LANGUAGE = Path('.github/projections/heft-language/projection.json')


def defined(glossary):
    terms = yaml.safe_load(glossary.read_text())['terms']
    return {entry['term'] for entry in terms if entry.get('definition', '').strip()}


def violations(glossary):
    for terms in json.loads(LANGUAGE.read_text())['inputs']['groups'].values():
        for term in terms:
            if term not in glossary:
                yield f'{term}: no matching glossary definition'

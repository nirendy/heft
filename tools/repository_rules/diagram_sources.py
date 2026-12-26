import json
from pathlib import Path

DIAGRAM_CODE = ('tools/source_readers/', 'tools/architecture_diagrams/')


def violations():
    for definition in Path('.github/projections').glob('*/projection.json'):
        extractor = json.loads(definition.read_text())['extractor']
        if isinstance(extractor, dict):
            for source in extractor['sources']:
                if not source.startswith(DIAGRAM_CODE) or '..' in Path(source).parts:
                    yield f'{definition}: {source} couples review output to unrelated tools; use source_readers or architecture_diagrams'

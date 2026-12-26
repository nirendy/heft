from pathlib import Path

from projections import request, result


def source_map():
    entities = {}
    links = {}
    for source in sorted(request.files()):
        path = Path(source)
        if not source.startswith(('apps/', 'crates/')) or path.suffix != '.rs':
            continue
        owner = path.parts[1].removeprefix('heft-')
        with (Path(request.root) / source).open('rb') as file:
            lines = sum(1 for _ in file)
        entities[source] = {
            'kind': owner, 'label': path.name, 'data': {'value': lines},
            'evidence': [{'kind': 'file', 'source': source}],
        }
        while path.parent.parts[1:]:
            parent = str(path.parent)
            entities[parent] = {'kind': 'folder', 'label': path.parent.name}
            links[f"contains:{path}"] = {'kind': 'contains', 'from': parent, 'to': str(path)}
            path = path.parent
    result(entities, links, schema='treemap/v0')


source_map()

import tomllib
from pathlib import Path

from tools.source_readers.cargo_dependencies import POLICY, dependencies, layout
from projections import request, result

ROOT = Path(request.root)


def boundaries():
    if not request.subject_exists('Cargo.toml'):
        return result(schema='architecture/v0')
    owners, workspace = layout(ROOT)
    crates = {}
    edges = []
    for directory, owner in owners.items():
        source = f'{directory}/Cargo.toml'
        name = owner['key']
        evidence = [{'kind': 'file', 'source': source}, {'kind': 'file', 'source': POLICY}]
        crates[name] = {
            'kind': 'crate', 'label': name, 'evidence': evidence,
            'data': {
                'name': name, 'type': directory, 'root': owner.get('root', ''),
                'allowed': owner['imports'],
            },
        }
        manifest = tomllib.loads((ROOT / source).read_text())
        for dep in dependencies(manifest, workspace):
            if dep.package.startswith('heft-'):
                edges.append(
                    {
                        'id': f'{name}:{dep.section}:{dep.target}:{dep.package}:{dep.alias}',
                        'kind': 'depends-on',
                        'from': name,
                        'to': dep.package,
                        'evidence': evidence,
                        'data': {
                            'section': dep.section, 'target': dep.target, 'alias': dep.alias,
                            'permitted': dep.package in owner['imports'],
                        },
                    }
                )
    result(schema='architecture/v0', entities=crates, relationships=edges)


boundaries()

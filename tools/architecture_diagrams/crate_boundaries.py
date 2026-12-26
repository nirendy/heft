import tomllib
from pathlib import Path

from tools.source_readers.cargo_dependencies import dependencies
from projections import fail, request, result

ROOT = Path(request.root)


def boundaries():
    if not request.subject_exists('Cargo.toml'):
        return result(schema='architecture/v0')
    workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']
    crates = {}
    edges = []
    files = set(request.files())
    for directory in workspace['members']:
        source = f'{directory}/Cargo.toml'
        if source not in files or (ROOT / source).is_symlink():
            fail(f'{source}: expected a workspace manifest')
        manifest = tomllib.loads((ROOT / source).read_text())
        name = manifest['package']['name']
        if not name.startswith('heft-') or directory not in {f'crates/{name}', f'apps/{name.removeprefix("heft-")}'}:
            fail(f'{source}: unknown workspace member {name}')
        evidence = [{'kind': 'file', 'source': source}]
        crates[name] = {'kind': 'crate', 'label': name, 'data': {'name': name}, 'evidence': evidence}
        for dep in dependencies(manifest, workspace['dependencies']):
            if dep.package.startswith('heft-'):
                edges.append(
                    {
                        'id': f'{name}:{dep.section}:{dep.target}:{dep.package}:{dep.alias}',
                        'kind': 'depends-on',
                        'from': name,
                        'to': dep.package,
                        'evidence': evidence,
                        'data': {'section': dep.section, 'target': dep.target, 'alias': dep.alias},
                    }
                )
    result(schema='architecture/v0', entities=crates, relationships=edges)


boundaries()

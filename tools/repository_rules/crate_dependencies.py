import tomllib

from tools.source_readers.cargo_dependencies import dependencies


def violations(manifests, owners, workspace):
    for directory, owner in owners.items():
        if directory != owner.get('root'):
            yield f"{directory}: {owner['key']} belongs in {owner.get('root', 'a declared root')}"
    allowed = {owner['key']: owner['imports'] for owner in owners.values()}
    for path, crate in manifests:
        manifest = tomllib.loads(path.read_text())
        if not manifest.get('lints', {}).get('workspace'):
            yield f'{path}: inherit workspace lints'
        for dep in dependencies(manifest, workspace):
            if not dep.inherited:
                yield f'{path}: declare {dep.alias} in the workspace'
            if dep.package.startswith('heft-') and dep.package not in allowed[f'heft-{crate}']:
                yield f'{path}: forbidden dependency on {dep.package}; remove {dep.alias} from {dep.section}'

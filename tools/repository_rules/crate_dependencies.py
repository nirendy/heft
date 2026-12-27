import tomllib
from pathlib import Path

import yaml

from tools.source_readers.cargo_dependencies import dependencies

RULES = Path('.github/projections/heft-boundaries/rules.yaml')


def allowed_imports():
    rules = yaml.safe_load(RULES.read_text())
    return {row['key']: row['imports'] for row in rules['tables']['crates']['rows']}


def violations(manifests):
    allowed = allowed_imports()
    workspace = tomllib.loads(Path('Cargo.toml').read_text())['workspace']['dependencies']
    for path, crate in manifests:
        manifest = tomllib.loads(path.read_text())
        if not manifest.get('lints', {}).get('workspace'):
            yield f'{path}: inherit workspace lints'
        if manifest['package']['name'] != f'heft-{crate}':
            yield f'{path}: package name must match its crate directory'
        for dep in dependencies(manifest, workspace):
            if not dep.inherited:
                yield f'{path}: declare {dep.alias} in the workspace'
            if dep.package.startswith('heft-') and dep.package not in allowed[f'heft-{crate}']:
                yield f'{path}: forbidden dependency on {dep.package}; remove {dep.alias} from {dep.section}'

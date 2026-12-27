import tomllib
from pathlib import Path
from typing import NamedTuple

import yaml


POLICY = '.github/projections/heft-boundaries/rules.yaml'


def layout(root=Path('.')):
    workspace = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']
    rows = yaml.safe_load((root / POLICY).read_text())['tables']['crates']['rows']
    policy = {row['key']: row for row in rows}
    by_root = {}
    for directory in workspace['members']:
        parts = Path(directory).parts
        if len(parts) != 2 or parts[0] not in ('apps', 'crates') or '..' in parts:
            raise SystemExit(f'Cargo.toml: invalid workspace directory {directory}')
        manifest = root / directory / 'Cargo.toml'
        if manifest.is_symlink() or not manifest.is_file():
            raise SystemExit(f'{directory}: expected a regular Cargo.toml')
        name = tomllib.loads(manifest.read_text())['package']['name']
        if name not in policy or set(policy[name]['imports']) - policy.keys():
            raise SystemExit(f'{POLICY}: unknown crate or import for {name}')
        by_root[directory] = policy[name]
    if len(rows) != len(by_root) or {row['key'] for row in by_root.values()} != policy.keys():
        raise SystemExit(f'Cargo.toml and {POLICY} must list each crate exactly once')
    return by_root, workspace['dependencies']


class Dependency(NamedTuple):
    package: str
    inherited: bool
    target: str
    section: str
    alias: str


def dependencies(manifest, workspace):
    for target, group in [('', manifest), *manifest.get('target', {}).items()]:
        for section in ('dependencies', 'dev-dependencies', 'build-dependencies'):
            for name, spec in group.get(section, {}).items():
                inherited = isinstance(spec, dict) and spec.get('workspace') is True
                if inherited and name not in workspace:
                    raise SystemExit(f'Cargo.toml: declare {name} in workspace.dependencies')
                declaration = workspace[name] if inherited else spec
                package = declaration.get('package', name) if isinstance(declaration, dict) else name
                yield Dependency(package, inherited, target, section, name)

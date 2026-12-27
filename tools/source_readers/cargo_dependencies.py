from typing import NamedTuple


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

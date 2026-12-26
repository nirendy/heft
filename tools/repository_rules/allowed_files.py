import re
from pathlib import Path
from typing import NamedTuple

from .crate_dependencies import allowed_imports

LIST = Path('tools/repository_rules/allowed_files.txt')
IGNORED = ['/target/', '.DS_Store', '/.github/projections/renderers/archify/']
CRATE_FILE = re.compile(
    r'(?:crates/heft-|apps/)([a-z]+)/((?:src|tests|benches|examples)/(?:[a-z0-9_]+/)*[a-z0-9_]+\.rs|Cargo\.toml)'
)


class CrateFile(NamedTuple):
    path: Path
    crate: str


def listed():
    return set(LIST.read_text().splitlines())


def missing(paths):
    if not regular(LIST):
        yield f'{LIST}: required regular project file missing'
        return
    for name in sorted(listed()):
        if name not in paths or not regular(Path(name)):
            yield f'{name}: required regular project file missing'


def unexpected(paths):
    if Path('.gitignore').read_text().splitlines() != IGNORED:
        yield 'Unexpected ignore rule'
    crates = allowed_imports()
    for name in sorted(paths - listed()):
        if not regular(Path(name)):
            yield f'{name}: expected a regular file'
        elif not crate_of(name, crates):
            yield f'{name}: unexpected project path'


def crate_files(paths):
    crates = allowed_imports()
    for name in sorted(paths - listed()):
        crate = crate_of(name, crates)
        if crate and regular(Path(name)):
            yield CrateFile(Path(name), crate)


def crate_of(name, crates):
    match = CRATE_FILE.fullmatch(name)
    return match[1] if match and f'heft-{match[1]}' in crates else None


def regular(path):
    return path.is_file() and not path.is_symlink()

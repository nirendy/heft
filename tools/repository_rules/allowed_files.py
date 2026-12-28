import re
from pathlib import Path
from typing import NamedTuple

LIST = Path('tools/repository_rules/allowed_files.txt')
IGNORED = ['/target/', '.DS_Store', '/.github/projections/renderers/archify/']
CRATE_FILE = re.compile(r'(?:src|tests|benches|examples)/(?:[a-z0-9_]+/)*[a-z0-9_]+\.rs|Cargo\.toml')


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


def unexpected(paths, owners):
    if Path('.gitignore').read_text().splitlines() != IGNORED:
        yield 'Unexpected ignore rule'
    for name in sorted(paths - listed()):
        if not regular(Path(name)):
            yield f'{name}: expected a regular file'
        elif not crate_of(name, owners):
            yield f'{name}: unexpected project path'


def crate_files(paths, owners):
    for name in sorted(paths - listed()):
        crate = crate_of(name, owners)
        if crate and regular(Path(name)):
            yield CrateFile(Path(name), crate)


def crate_of(name, owners):
    parts = Path(name).parts
    owner = owners.get('/'.join(parts[:2]))
    return owner['key'].removeprefix('heft-') if owner and CRATE_FILE.fullmatch('/'.join(parts[2:])) else None


def regular(path):
    return path.is_file() and not path.is_symlink()

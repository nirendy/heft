import argparse
import subprocess
import tomllib
from pathlib import Path

from tools.releases.release_notes import current_version, notes

SHIPPED = ('apps/', 'crates/')


def git(*arguments):
    return subprocess.check_output(['git', *arguments], text=True)


def version_number(version):
    return tuple(map(int, version.split('.')))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description='Fail when a change to Heft is missing from CHANGELOG.md')
    parser.add_argument('base', help='the commit the change starts from')
    base = parser.parse_args().base
    version = current_version()
    notes(Path('CHANGELOG.md').read_text(), version)
    previous = tomllib.loads(git('show', f'{base}:Cargo.toml'))['workspace']['package']['version']
    changed = git('diff', '--name-only', base, 'HEAD').splitlines()
    ships = any(path.startswith(SHIPPED) for path in changed)
    if version != previous:
        if version_number(version) <= version_number(previous):
            raise SystemExit(f'Choose a version newer than {previous}.')
    elif ships:
        reasons = git('log', f'{base}..HEAD', '--format=%(trailers:key=No-changelog,valueonly)').split()
        if 'CHANGELOG.md' in changed or not reasons:
            raise SystemExit(
                f'Raise {previous} for this release and add dated notes. Use a patch for fixes or '
                'a minor for new features. For internal changes only, leave the changelog alone '
                'and end a commit message with "No-changelog: <why>".'
            )

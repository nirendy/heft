import argparse
import subprocess
from pathlib import Path

from tools.releases.release_notes import current_version, notes

SHIPPED = ('apps/', 'crates/')


def git(*arguments):
    return subprocess.check_output(['git', *arguments], text=True)


def missing_entry(changed, reasons):
    ships = any(path.startswith(SHIPPED) for path in changed)
    return ships and 'CHANGELOG.md' not in changed and not reasons


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description='Fail when a change to Heft is missing from CHANGELOG.md')
    parser.add_argument('base', help='the commit the change starts from')
    base = parser.parse_args().base
    notes(Path('CHANGELOG.md').read_text(), current_version())
    changed = git('diff', '--name-only', f'{base}...HEAD').splitlines()
    reasons = git('log', f'{base}..HEAD', '--format=%(trailers:key=No-changelog,valueonly)').split()
    if missing_entry(changed, reasons):
        raise SystemExit(
            'Add a line under "Unreleased" in CHANGELOG.md. If nobody using Heft would notice the '
            'change, end a commit message with "No-changelog: <why>" instead.'
        )

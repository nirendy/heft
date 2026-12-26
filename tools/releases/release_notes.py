import argparse
import re
import tomllib
from pathlib import Path


def current_version():
    return tomllib.loads(Path('Cargo.toml').read_text())['workspace']['package']['version']


def notes(changelog, version):
    section = re.search(
        rf'^## \[{re.escape(version)}\] - \d{{4}}-\d{{2}}-\d{{2}}\n(.*?)(?=^## \[|^\[[^\]]+\]: |\Z)',
        changelog,
        re.MULTILINE | re.DOTALL,
    )
    text = section[1].strip() if section else ''
    if not text:
        raise SystemExit(f'CHANGELOG.md: add "## [{version}] - YYYY-MM-DD" with what changed')
    return text


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description='Print what CHANGELOG.md says about a version')
    parser.add_argument('version', nargs='?', default=None, help='default: the version in Cargo.toml')
    options = parser.parse_args()
    print(notes(Path('CHANGELOG.md').read_text(), options.version or current_version()))

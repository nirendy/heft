import json
import subprocess
import sys
from pathlib import Path

BENCH = Path('crates/heft-lenses/benches/disk.rs')


def report(candidate=Path.cwd(), base=None):
    comparable = (
        base is not None
        and (base / BENCH).is_file()
        and (base / BENCH).read_bytes() == (candidate / BENCH).read_bytes()
        and (base / 'rust-toolchain.toml').read_bytes() == (candidate / 'rust-toolchain.toml').read_bytes()
    )
    before = measure(base) if comparable else {}
    after = measure(candidate)
    if comparable and before.keys() != after.keys():
        raise SystemExit('Base and candidate produced different workloads')
    print('## Lens performance')
    print(f'Candidate `{revision(candidate)}`', end='')
    if comparable:
        print(f' vs base `{revision(base)}` on the same runner.')
    else:
        print(' · baseline only (no matching base workload and toolchain).')
    print('\nOptimized, in memory. Median elapsed time with 95% bootstrap interval. Lower is better. Informational only.\n')
    print('| Operation | Files | Samples | Base (ms) | Candidate (ms) | Change |')
    print('|---|---:|---:|---:|---:|---:|')
    for key, (median, low, high, count) in sorted(after.items()):
        operation, files = key
        previous = delta = '—'
        if key in before:
            reference = before[key][0]
            previous = f'{reference:.2f}'
            delta = f'{median / reference - 1:+.1%}'
        print(f'| {operation} | {files:,} | {count} | {previous} | {median:.2f} [{low:.2f}, {high:.2f}] | {delta} |')


def revision(root):
    return subprocess.check_output(['git', 'rev-parse', '--short', 'HEAD'], cwd=root, text=True).strip()


def measure(root):
    subprocess.run(
        ['cargo', 'bench', '--locked', '-p', 'heft-lenses', '--bench', 'disk', '--', '--noplot'],
        cwd=root, stdout=sys.stderr, check=True,
    )
    samples = {}
    for path in (root / 'target/criterion/disk').glob('*/*/new'):
        estimate = json.loads((path / 'estimates.json').read_text())['median']
        interval = estimate['confidence_interval']
        count = len(json.loads((path / 'sample.json').read_text())['times'])
        samples[path.parent.parent.name, int(path.parent.name)] = (
            estimate['point_estimate'] / 1e6, interval['lower_bound'] / 1e6, interval['upper_bound'] / 1e6, count,
        )
    if not samples:
        raise SystemExit('No Criterion disk samples found')
    return samples


if __name__ == '__main__':
    report(*(Path(arg) for arg in sys.argv[1:]))

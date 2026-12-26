# Changelog

What changed for people who use Heft. Versions follow [Semantic Versioning](https://semver.org): before 1.0, a new feature raises the middle number and a fix raises the last one.

## [Unreleased]

### Added

- In Browse, choose a scan folder, refresh one subtree or start a fresh scan at `/` even with items selected. Scan history shows recent attempts, scope, times, read errors where available and saved snapshots.
- Check whether Heft could list the current folder and open Full Disk Access settings on macOS.
- Edit Places separately for each host. Choose which shortcuts and volumes appear without changing lens rules.
- Show Last Changed, Created and Last Accessed in Browse. Item dates explains what each date means and lets you check Spotlight on macOS.
- **Rename, make folders, copy and move in Browse, on this machine and on hosts over SSH.** Choose where items go by opening folders on the same host. Long copies show progress and can be cancelled. Nothing is ever overwritten or merged: Heft reports the clash and leaves both sides alone, and a move to another disk removes the original only once the copy is complete.
- `heft rename`, `heft mkdir`, `heft copy` and `heft move` do the same from the command line. Each shows what would happen first and needs the identity from that preview to go ahead.
- Preview which version folders to keep, pin exceptions and review older versions without staging or deleting them.

### Changed

- Heft now picks up changes to marks, rules and saved views without **Apply & Reload**. If you have unsaved edits, Heft asks which version to keep. ([#36](https://github.com/nirendy/heft/pull/36))
- Browse distinguishes scanned allocation from volume usage and explains why shared blocks can make cleanup estimates misleading. Matching places shows the full filtered allocation alongside the limited list of locations.

### Fixed

- If a move copies an item but leaves part of the original behind, Heft no longer counts it as moved.
- Long Material rules wrap so the coverage audit and tester remain visible. Saved Views and mark fields stay open while you type.
- A failed action no longer forgets which Undo is still running.
- Browse avoids counting unchanged hard links twice when listing files or refreshing a folder inside a larger scan.
- Permanent deletion retries a nonempty folder once after rechecking its identity. Persistent errors remain visible.

## [0.6.0] - 2026-12-26

### Added

- Downloads for every version: `Heft.dmg` for macOS on Apple silicon and Intel, and `heft-agent` for macOS and Linux.
- The macOS download carries the helper for every kind of host, so connecting to a server no longer needs Rust or a cross-build.
- Settings shows the version you are running, with a link to what changed.
- This changelog.

## [0.5.0] - 2026-12-25

### Added

- **Network is a resource like disk, CPU and memory.** It has its own page showing which program uses how much, and works with lenses, snapshots, comparison and `--resource network`. ([#27](https://github.com/nirendy/heft/pull/27))
- The network pop-up in the menu bar lists the apps using the most.

### Changed

- The <kbd>5</kbd> key opens Network. Lenses and Settings moved to <kbd>6</kbd> and <kbd>7</kbd>.
- `--json` trees say `"unit": "bytes"` instead of `"is_byte_unit": true`.
- Each program has its own folder in `apps/`. ([#24](https://github.com/nirendy/heft/pull/24))

## [0.4.0] - 2026-12-25

Everything since 0.3.0, which had kept its number through many changes.

### Added

- **Meters in the macOS menu bar for any host.** Each can be off, always there, or there only above a limit. ([#23](https://github.com/nirendy/heft/pull/23))
- **One Browse page for every host.** Folders are read live, and lenses work while you navigate. ([#17](https://github.com/nirendy/heft/pull/17), [#19](https://github.com/nirendy/heft/pull/19))
- **A process table** that sorts, updates by itself, and groups helpers under their app. ([#16](https://github.com/nirendy/heft/pull/16))
- <kbd>⌘Z</kbd> puts back what Heft moved to the Trash. ([#18](https://github.com/nirendy/heft/pull/18))
- Reopen saved disk captures, and explore CPU and memory through the same lenses. ([#9](https://github.com/nirendy/heft/pull/9))
- Copy reviewed files to another volume or an rclone remote, and verify the copy. ([#7](https://github.com/nirendy/heft/pull/7))
- Hide, restore and group hosts. ([#13](https://github.com/nirendy/heft/pull/13))
- An icon, a README and the MIT license. ([#21](https://github.com/nirendy/heft/pull/21), [#22](https://github.com/nirendy/heft/pull/22))

### Changed

- The Linux helper runs on any distribution. A host with an older helper can still be read while the new one is on its way.
- One reading of a host now serves both the window and the menu bar.

### Fixed

- Lens names with a typo are refused instead of silently matching nothing, disk space is counted once, and large scans use less memory. ([#14](https://github.com/nirendy/heft/pull/14))
- "Stage All Safe" no longer stages items that need a check first. ([#15](https://github.com/nirendy/heft/pull/15))
- The chart follows you when you switch hosts. ([#20](https://github.com/nirendy/heft/pull/20))
- A scan ends when its host goes away. ([#11](https://github.com/nirendy/heft/pull/11))

### Security

- Heft no longer removes files on other hosts. ([#15](https://github.com/nirendy/heft/pull/15))

## [0.3.0] - 2026-12-18

### Added

- `heft review` ranks what to clean up, and `heft tag` previews and saves a lens rule. ([#4](https://github.com/nirendy/heft/pull/4))

### Security

- Before removing a file, Heft checks that it is still the one you saw in the scan. ([#5](https://github.com/nirendy/heft/pull/5))

## [0.2.0] - 2026-12-18

### Security

- After a failed or cancelled scan, old results can no longer be used for cleanup. ([#2](https://github.com/nirendy/heft/pull/2))

## [0.1.0] - 2026-12-18

- First version: scan and compare disk use, see CPU and memory, group everything by lens, and connect to other hosts over SSH.

[Unreleased]: https://github.com/nirendy/heft/commits/main
[0.6.0]: https://github.com/nirendy/heft/releases/tag/v0.6.0
[0.5.0]: https://github.com/nirendy/heft/compare/1ce6de1...b53c955
[0.4.0]: https://github.com/nirendy/heft/compare/e3435d5...1ce6de1
[0.3.0]: https://github.com/nirendy/heft/compare/2ec1366...e3435d5
[0.2.0]: https://github.com/nirendy/heft/compare/1f7e023...2ec1366
[0.1.0]: https://github.com/nirendy/heft/commit/1f7e023

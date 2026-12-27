# Changelog

What changed for people who use Heft. Versions follow [Semantic Versioning](https://semver.org): before 1.0, a new feature raises the middle number and a fix raises the last one.

## [Unreleased]

### Changed

- Menu bar panels close when you click their meter again. Drag a panel by its title to keep it open anywhere; it returns to its meter the next time you open it. Each panel can switch resource, list use by any lens instead of by app, save a snapshot and change its own menu bar limit.

- A host's dashboard is now one page with a card for each resource. Every card shows live use, what makes it up, related temperatures and the busiest apps. Click the title or chart to open that resource, or click an app to find its processes. GPU, battery and connected device charge appear only on hosts that report them.

- The CPU, memory and network pages show the same readings beside a chart that covers up to 24 hours, in minute averages from this session. Click one of the most recent moments to see its processes. The Disk page shows free space and current transfer rates.

- A host's menu bar meters and the Settings sections now sit at the top of the page instead of in a side column or under the host card. **Snapshot** and the Inspector toggle are at the top right of every resource page.

- Filter processes by CPU, memory, parent, user, state or regular expression and choose a Unix signal from a process menu. Inspect a process for its parent, runtime, CPU history and disk activity. Live history shares repeated paths and Heft samples app network traffic less often.

- CPU, RAM and disk menu bar panels now show usage rings, recent activity and the busiest apps. Supported hosts also report CPU time by type, memory composition and disk transfer rates. The panels use the same units and resource colors as the window.

- Heft now picks up changes to marks, rules and saved views without **Apply & Reload**. If you have unsaved edits, Heft asks which version to keep. ([#36](https://github.com/nirendy/heft/pull/36))

### Fixed

- Memory on macOS now includes processes owned by the system and other users, such as WindowServer. macOS hid them from Heft, so they were missing from the busiest apps.

- A disk mounted in two places, such as the macOS system and data volumes, is listed once.

- Web views and helpers count toward the app they work for instead of appearing as `com.apple.WebKit.WebContent`.

- Memory pressure shows the same percentage as other monitors. Heft used to show its inverse, the share still available.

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

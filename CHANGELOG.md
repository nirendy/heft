# Changelog

What changed for people who use Heft. Versions follow [Semantic Versioning](https://semver.org): before 1.0, a new feature raises the middle number and a fix raises the last one.

## [Unreleased]

### Added

- **See why something has its mark.** Click a mark, or run `heft explain` with a path, PID or program name. You see which rule won, which rules lost and why, and what else a new mark would change. With `--host` it works on your other hosts, and `heft tag` also says what the new rule covers. ([#28](https://github.com/nirendy/heft/issues/28))
- **Write down why you made a decision.** Click a mark and add a short note, such as "my last rollback copy". You see it in the list, the inspector, Cleanup, `heft explain` and before a file goes to the Trash. Agents read and write notes with `heft note`. ([#30](https://github.com/nirendy/heft/issues/30))
- **Mark the same folder differently on each host.** Choose "Only on" when you mark something or add a note, use `--only-on` with `heft tag` and `heft note`, or write `build-box:/srv/data` in the rules file. ([#28](https://github.com/nirendy/heft/issues/28))
- **A browser started by a test can count for that project,** while your own browser doesn't. Processes without a mark can take it from the process that started them. New rules files do this for Project. In an existing file, turn it on in Lenses or with `heft lenses --from-parent Project --apply`. ([#28](https://github.com/nirendy/heft/issues/28))
- `heft note move` turns the marks of a lens you used for explanations into notes. It keeps a copy of the old lens file.

### Changed

- **Update every copy of Heft that uses the same lens file.** Heft 0.6.0 and older open a file with these additions, but ignore rules for one host and show the mark for every host instead. When they save the file, they keep those rules but drop your notes and the setting that lets processes take a mark from the process that started them.
- Heft now picks up changes to marks, rules and saved views without **Apply & Reload**. If you have unsaved edits, Heft asks which version to keep. ([#36](https://github.com/nirendy/heft/pull/36))
- Rule Conflicts also lists the same path or name given to two marks. Which mark wins hasn't changed.
- `heft tag` writes a path in your home folder as `~/…`, as the app does, so the rule also fits hosts with another home folder.

### Fixed

- CPU, memory and network pages of another host use the home folder of that host for `~` before you open its files.
- A process that moves to another project's folder changes its mark right away.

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

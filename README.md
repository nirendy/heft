<img src="apps/macos/icon/heft.svg" alt="" width="96">

# Heft

**See what is filling your disk, not just how big it is.**

Heft is a native desktop app and a command line tool for disk, CPU, memory and network. It groups files and processes by what they are, so you can tell a 35 GiB build folder you can recreate from 18 GiB of video you can't. It works on your own machine and on any host you can reach over SSH.

[![Heft grouping a full disk by what can be recreated](https://raw.githubusercontent.com/nirendy/heft/assets/readme/heft.webp)](https://github.com/nirendy/heft/blob/assets/readme/heft.mp4)

<sub>[Watch with sound](https://github.com/nirendy/heft/blob/assets/readme/heft.mp4) (23 s). Every picture here shows made-up demo data.</sub>

## Lenses

A size map tells you that `~/Library` is big. It doesn't tell you what you can delete. Heft answers that with **lenses**: questions it asks about every file and process.

| Lens | Question | Some answers |
|---|---|---|
| **Care** | Can it be recreated, or must it be kept? | Regenerable, Review, Important |
| **Material** | What kind of data is this? | Build Artifacts, Caches, Media, Source Code |
| **Tool** | Which tool or app owns it? | Rust, Node, Docker, Xcode |
| **Activity** | What is it used for? | Development, AI, Browsing |
| **Project** | Which project uses it? | one per folder in `~/repos` |
| **Workspace** | Which part of the machine is it in? | Repositories, User Caches |
| **Decision** | What did you decide? | whatever you write |

Group by one lens or several, open an answer like a folder, and the list and chart follow. In the picture below, 90 of 171 GiB can be recreated.

![Home folder grouped by Care](https://raw.githubusercontent.com/nirendy/heft/assets/readme/group.png)

The answers come from plain rules in a YAML file. Click any lens cell in a table to change its answer or add a new one, and Heft writes the rule for you:

```yaml
- dimension: Decision
  policy:
    question: What did the user decide?
  marks:
    Archive:
    - ~/repos/tiny-synth
```

## What you can do with it

- **Browse any host live.** Folders are read as you open them. Sizes come from the last scan. See them as a list, sunburst, treemap or Sankey diagram.
- **Find what's safe to clear.** Cleanup lists only what your rules mark as Regenerable.
- **See what is running.** Group CPU, memory and network use by app, parent or name, or show individual processes. The table and charts use the same groups and lens filters.
- **Watch every host from the menu bar (macOS).** Disk, CPU, memory and network each have a meter. For each host, a meter can be off, always there, or appear only above a limit you set. Click a meter for recent activity and the busiest apps, click it again to close the panel, or drag the panel by its title to keep it open. Switch the list from apps to any lens to see the same use by tool, project or your own marks. CPU shows per-core use and load averages. Memory breaks down app, wired and compressed memory on macOS. It shows the macOS memory pressure level with the pressure percentage, which is 100 minus `kern.memorystatus_level`. Disk shows space on your main volume alongside reads and writes across all drives. Temperature and other hardware readings depend on the host and helper version. Closing the window leaves them running.
- **See what changed.** Click a saved scan on the disk time bar, or drag between two, to see what grew. On the CPU, memory and network pages, click or drag on the time bar to see what was unusual then.
- **Find duplicates.** Files are matched by content, not by name.

![Processes with their tool, activity and project](https://raw.githubusercontent.com/nirendy/heft/assets/readme/processes.png)

## Install

**macOS:** download [`Heft.dmg`](https://github.com/nirendy/heft/releases/latest/download/Heft.dmg) and drag Heft to Applications. It runs on Apple silicon and Intel. Apple hasn't checked it, so macOS blocks it the first time: open **System Settings → Privacy & Security** and click **Open Anyway**.

**Command line only,** on macOS or Linux: get `heft-agent` from the [latest release](https://github.com/nirendy/heft/releases/latest).

See [what changed](CHANGELOG.md) in each version.

To build it yourself, you need [Rust](https://rustup.rs); `rustup` picks up the right version from the repository.

```sh
git clone https://github.com/nirendy/heft
cd heft
cargo build --release
./target/release/heft
```

`heft` with no arguments, or with a folder, opens the app. With a command, it is the CLI. `heft-agent` is the CLI alone, for machines without a screen.

On macOS, give Heft **Full Disk Access** (System Settings → Privacy & Security), or it will skip protected folders and macOS will keep asking.

## Command line

The CLI was designed for coding agents: short output, small rows folded, and a hint at the next step.

```console
$ heft scan ~ --lens-route Care
disk /Users/you · 171 GiB · 372 files · 0.0s · by Care
 90.1 GiB  53%  Regenerable
   54.6 GiB  32%  ~/repos
   21.9 GiB  13%  ~/Library
   7.10 GiB   4%  ~/.cache/uv
   3.68 GiB   2%  ~/.cargo/registry/cache
   2.78 GiB   2%  ~/.npm/_cacache
 44.8 GiB  26%  Review
 …
```

| Command | What it does |
|---|---|
| `heft scan ~ --view "regenerable cleanup"` | Scan a folder using a saved view |
| `heft review ~` | Rank cleanup candidates and folders no rule covers |
| `heft tag ~/repos/tiny-synth Decision Archive` | Preview a new rule; add `--apply` to save it |
| `heft snapshot save ~` | Save the state of the disk |
| `heft changes ID` | Show what grew since that snapshot |
| `heft status` | Show CPU, memory, network, volumes and the busiest processes |
| `heft dupes ~/Documents` | Find duplicate files |

Text and [TOON](https://github.com/toon-format/toon) are the default formats; add `--json` for JSON. Agents can read [`skills/heft/SKILL.md`](skills/heft/SKILL.md) to learn how to use it.

## Other hosts

Add a host in the app, or let Heft find the ones in `~/.ssh/config`. It uses your normal SSH setup and opens no ports.

For full speed, Heft puts a small agent in `~/.cache/heft` on the host. The macOS download includes it for macOS and Linux. If you built Heft yourself, it builds the agent there if the host has Rust. Heft keeps the agent up to date when it starts. Settings → **Hosts & SSH** shows its state on each host and updates it by hand. To stop automatic updates, turn off **Keep agents up to date** there. Without the agent, Heft reads the host through plain SSH commands.

## Safety

- **Files go to the Trash** after one confirmation. On macOS, <kbd>⌘Z</kbd> puts them back. Permanent delete is a separate choice you can turn off.
- **Some things can't be removed:** your home folder and anything that contains it, top-level folders, mount points, system files, and folders that hold your projects.
- **Heft checks again before it acts.** If a file changed since you selected it, it stays.
- **Files on other hosts can be browsed and marked, not removed.** That stays off until Trash and restore are proven there.

## Where it keeps things

Rules, settings, hosts and snapshots are in `~/Library/Application Support/heft` on macOS and `~/.config/heft` on Linux. The rules are in `lenses/config.yaml`. Heft watches the active file for changes to marks, rules and saved views. If you have unsaved edits, you can load the file or overwrite it with your edits. If Heft can’t read the file, it keeps the current lenses until you fix it.

## Status

The desktop app runs on macOS and hasn't been tried on Linux or Windows. Linux hosts work over SSH. Renaming, copying and moving files aren't built yet.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
git config core.hooksPath .githooks   # checks the repository rules on commit; needs uv
```

[CONTRIBUTING.md](CONTRIBUTING.md) covers the changelog and releases.

`apps/` holds the programs. Each only puts together what it needs from `crates/`, so another system gets its own folder there.

| Program | What it is |
|---|---|
| `apps/macos` | `heft`: the window, the menu bar meters and the CLI |
| `apps/agent` | `heft-agent`: the CLI alone, and the helper on remote hosts |

| Crate | Job |
|---|---|
| `heft-window`, `heft-ui` | The window ([egui](https://github.com/emilk/egui)), charts, tables, themes |
| `heft-menubar` | Meters in the macOS menu bar and their pop-ups |
| `heft-cli` | Commands and the SSH protocol |
| `heft-application` | Browsing, scans, live readings and saved history, shared by the window and the menu bar |
| `heft-lenses` | Rules and grouping |
| `heft-scanner` | Disk scans, processes, Trash, duplicates |
| `heft-remote` | SSH hosts and installing the agent |
| `heft-core`, `heft-config` | Shared types, safety rules, settings files |

## License

[MIT](LICENSE)

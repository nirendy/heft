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

- **Browse any host live.** Folders are read as you open them. Sizes come from the last scan. See them as a list, sunburst or treemap.
- **Find what's safe to clear.** Cleanup lists only what your rules mark as Regenerable.
- **See what is running.** CPU, memory and network tables have trends, an app view, a process tree and the same lens columns.
- **Watch every host from the menu bar (macOS).** Disk, CPU, memory and network each have a meter. For each host, a meter can be off, always there, or appear only above a limit you set. Click one for a chart and the apps using the most. Closing the window leaves them running.
- **See what changed.** Save a snapshot, then compare it with a later one, or with what is running right now.
- **Find duplicates.** Files are matched by content, not by name.
- **Watch several machines.** `heft serve` records your hosts over time and can send alerts to a webhook.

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

For full speed, Heft puts a small agent in `~/.cache/heft` on the host. The macOS download includes it for macOS and Linux. If you built Heft yourself, it builds the agent there if the host has Rust. To turn this off, use "Auto-provision remote agent" in Settings. Without the agent, Heft reads the host through plain SSH commands.

## Safety

- **Files go to the Trash** after one confirmation. On macOS, <kbd>⌘Z</kbd> puts them back. Permanent delete is a separate choice you can turn off.
- **Some things can't be removed:** your home folder and anything that contains it, top-level folders, mount points, system files, and folders that hold your projects.
- **Heft checks again before it acts.** If a file changed since you selected it, it stays.
- **Files on other hosts can be browsed and marked, not removed.** That stays off until Trash and restore are proven there.

## Design a disk view

Open **Views & Lenses** on a completed scan or saved snapshot. Choose the scope and any conditions. **Default order** sets the questions to ask everywhere. On a row, **Split by** previews how each available lens would divide that branch. Pick a lens, expand the row to add or reorder more levels, or choose **Stop here**. **Use inherited order** removes the local choice.

**Definition** lets you copy or edit the same view as YAML. For example, with the following lenses and marks, this view asks different questions about development files and temporary files.

```yaml
scope: /
filters: {}
levels: [!Lens Purpose, !Lens Material]
branches:
  - under: [{by: !Lens Purpose, value: Development}]
    levels: [!Lens Project, !Lens Material]
  - under: [{by: !Lens Purpose, value: Temporary}]
    levels: [!Lens Tool]
  - under: [{by: !Lens Purpose, value: null}]
    levels: [Location]
```

Each `under` lists the full sequence of grouping choices and values from the root. Add another step to target a deeper branch. A matching branch replaces the rest of the order. An empty `levels: []` ends the branch. Unmatched branch definitions stay inactive until that exact path appears again. `Location` consumes the next path component relative to the scope. `!Lens Location` names a lens. Use `filters: {Material: null}` to select only items unmarked by Material across the view.

**Apply to draft** validates the definition. Save with a new name to compare alternatives. Designs live in `disk-views.yaml` by host. The coverage bar counts each selected item once, using only lenses encountered on its branch. A blank may be expected. A mark in an ancestor does not fill a gap in a child lens. Check the percentage of bytes marked within that branch.

## Where it keeps things

Rules, settings, hosts and snapshots are in `~/Library/Application Support/heft` on macOS and `~/.config/heft` on Linux. The rules are in `lenses/config.yaml`. Heft watches the active file for changes to marks, rules and saved views. If you have unsaved edits, you can load the file or overwrite it with your edits. If Heft can’t read the file, it keeps the current lenses until you fix it.

## Status

Heft is at version 0.3. The desktop app runs on macOS and hasn't been tried on Linux or Windows. Linux hosts work over SSH. Renaming, copying and moving files aren't built yet.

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
| `heft-cli` | Commands, the SSH protocol and the `serve` API |
| `heft-application` | Browsing, scans, history and alerts, shared by the window and the CLI |
| `heft-lenses` | Rules and grouping |
| `heft-scanner` | Disk scans, processes, Trash, duplicates |
| `heft-remote` | SSH hosts and installing the agent |
| `heft-core`, `heft-config` | Shared types, safety rules, settings files |

## License

[MIT](LICENSE)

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

Add a note to a mark to say why, such as "my last rollback copy". It covers everything in that folder until a different mark replaces it, and `heft note show PATH` prints it, so an agent can check before it asks you again.

### When several rules match

Click a mark to see the rule that gave it, the rules that lost and why, and what else a new mark there would change. `heft explain` says the same on the command line. Heft decides in this order:

1. For a process, its program comes first, then its working folder, then its name.
2. The rule closest to the item wins, so a rule for `~/repos/app/target` beats one for `~/repos`.
3. In the same folder, an exact path beats a name inside a folder (`~/repos/**/target`), then a pattern, a bare name, the start of a name, and one mark per folder (`each`).
4. After that, a rule for this host beats one for every host, and a longer pattern beats a shorter one.

A rule applies on every host, with `~` as the home folder of that host. Put a host name in front to limit it: `build-box:/srv/data`. This machine is `local`. A note follows the mark it explains: if one host has its own mark, a note about the mark for every host isn't shown as the reason there. `heft explain` still lists it next to the rule it belongs to.

A browser that a test starts can count for the project being tested, while your own browser doesn't. Turn on `from_parent` for a lens, and a process it leaves without a mark takes the mark of the process that started it, along with the note that explains it:

```yaml
- dimension: Project
  policy:
    from_parent: true
  each:
  - ~/repos/*
```

New rules files have this on for Project. Existing files stay as they are until you turn it on in Lenses or with `heft lenses --from-parent Project --apply`.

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
| `heft note set ~/repos/tiny-synth Decision "Last working demo"` | Preview a note that says why; add `--apply` to save it |
| `heft note show ~/repos/tiny-synth` | Show the marks and notes for a path |
| `heft explain ~/repos/tiny-synth` | Show which rules decide its marks, and why. Also takes a PID or program name |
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

## Where it keeps things

Rules, settings, hosts and snapshots are in `~/Library/Application Support/heft` on macOS and `~/.config/heft` on Linux. The rules are in `lenses/config.yaml`. Heft watches the active file for changes to marks, rules and saved views. If you have unsaved edits, you can load the file or overwrite it with your edits. If Heft can’t read the file, it keeps the current lenses until you fix it.

If you used the marks of another lens as explanations, `heft note move Reason Decision` shows how they would look as notes on your decisions. With `--apply` it moves them, and keeps the old file next to the new one as `config.yaml.before-move-1`. Copy that file back to undo it.

Heft 0.6 and older ignore rules for one host, and drop notes and `from_parent` when they save the file. Update every copy of Heft that uses the file first.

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

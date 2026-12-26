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

## Follow an agent (experimental)

Agent review starts off. Turn it on in **Settings → General & Theme → Agent review (experimental)**. Turning it off closes the review window without answering pending proposals and blocks new CLI reports on that machine. It leaves previous decisions and saved reports intact. On a separate headless reporting host, set `experimental_agent_review: true` in Heft’s `settings.yaml` for the session and remove that key to disable it.

To omit the experiment entirely, build with `cargo build --release --no-default-features -p heft-macos -p heft-agent`. Both app manifests enable the `agent-review` Cargo feature. Remove it from their defaults to stop shipping the experiment. Verify that configuration with `cargo test --workspace --no-default-features`.

For permanent removal, delete the viewer (`heft-window/src/follow.rs` and its directory), recorder (`heft-cli/src/investigation.rs`), report types (`heft-application/src/review.rs`) and switch reader (`heft-config/src/review.rs`). Search for `agent-review` to find the Cargo wiring and conditional hooks, then remove the review strings at the start of `heft-ui/src/en.rs` and this section. Old settings files need no migration.

Start the desktop app with `heft --follow-agent` for a dedicated review window. An agent can launch it as a subprocess and stream inspections to stdin. Heft waits for you to click **Start following** before reading them. **Stop following** or **Esc** closes the viewer. Following never grants permission.

### Share a CLI investigation

In a dedicated shell, use a private file for one session. Only share it with someone who can see the commands, process names, executable paths and lens marks. This example starts a viewer and sends it a live memory report.

```sh
export HEFT_FOLLOW_LOG="$(mktemp)"
tail -n +1 -f "$HEFT_FOLLOW_LOG" | heft --follow-agent &
HEFT_FOLLOW_NOTE="Check which tools account for memory use." \
  heft snapshot show live --resource memory --lens-route Activity,Tool
```

While the variable is set, each CPU or memory `snapshot show` appends a report (up to 1 MiB). Select any of the last 32 reports and explore it as a treemap, sunburst or list. **Follow latest** resumes tracking. Unset `HEFT_FOLLOW_LOG` when finished and remove the private log after the reader exits.

For a batch, capture a memory snapshot and run `heft snapshot show ID --resource memory --focus Tool= --propose-tools rules.json`. Each rule must identify a distinct set of previously unmarked processes in that sample. Use executable names present on your host.

```json
{"revision":1,"rules":[
  {"mark":"Codex","pattern":"**/bin/codex-code-mode-host","why":"The helper belongs to the Codex package."},
  {"mark":"SSHFS","pattern":"**/bin/.sshfs-wrapped","why":"This wrapper launches the SSH filesystem client."}
]}
```

The CLI tests the rules in memory. The preview covers that sample only. The rules may also affect disk paths and future CPU samples. A controller reads JSON replies from stdout. A `revise` reply contains label edits and feedback, with no authorization. Send an updated batch with a higher revision. Only unchanged selections on the same host and snapshot carry over. For `approve`, verify the host, snapshot, revision and exact selected rules and evidence against the current proposal before acting once. A `decline` rejects the batch. Heft itself never writes these rules.

### Review and discuss

**Before and after** compares the same memory sample under the original and proposed Tool labels. The first batch previews all rules. Clear a checkbox to exclude it from the comparison and the eventual decision. **Review selected** shows the exact patterns before you approve. New reports do not move the comparison to another snapshot. **Investigation** opens the underlying reports.

**Minimize to Heft** keeps the review in a strip above the normal workspace. **Open agent review** restores your selections and draft. While minimized, Esc belongs to the normal workspace.

Connect the controller to both stdin and stdout to support a conversation. **Send to agent** emits a `revise` event. Forward its feedback to the agent handling this session. The agent can send a single line such as `{"reply":"SSHFS identifies the tool but does not tell us which project owns the mount."}` back to stdin (up to 512 UTF-8 bytes of text). A reply is informational. It cannot select rules or authorize a change. The simple shell pipeline above only displays reports and prints decisions.

### Send simple inspections

Use a separate session for simple reports. Paste these two lines into its terminal, one at a time, leaving stdin open.

```jsonl
{"machine":"demo","start":"2026-12-25T12:00:00Z","end":"2026-12-25T12:05:00Z","processes":[{"pid":42,"name":"worker"}]}
{"machine":"demo","start":"2026-12-25T12:00:00Z","end":"2026-12-25T12:05:00Z","processes":[{"pid":42,"name":"worker"}],"proposal":{"id":1,"target":"Demo chart legend","change":"Rename worker to Test worker","why":"Distinguish the test sample"}}
```

The left pane follows the latest report. The right pane keeps the original scope of a proposal until you decide. Heft displays what the agent reports and never executes the change. Choose **Cancel** at the invitation or **Stop following** during review. **Esc** works at any time. Closing the review window leaves a pending proposal unanswered. It does not stop the external agent or revoke a decision already sent.

Send one newline-terminated JSON object per inspection (64 KiB maximum), with RFC 3339 timestamps and at least one process. Use increasing positive integer proposal IDs, one outstanding proposal at a time. Read one JSON line from stdout per decision. It contains `decision` (`approve` or `decline`) and `inspection` (the complete proposed inspection with timestamps normalized to UTC). Only an explicit approval matching that exact proposal in this session counts, once. Treat closure, invalid input, missing replies and mismatches as no permission.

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

## Where it keeps things

Rules, settings, hosts and snapshots are in `~/Library/Application Support/heft` on macOS and `~/.config/heft` on Linux. The rules are in `lenses/config.yaml`.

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

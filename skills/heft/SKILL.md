---
name: heft
description: Use native Heft to tag or untag files and folders with Lens rules, investigate disk usage and duplicates, and review what to move to Trash on a local or SSH host.
---

# Heft

Treat “remove a tag” as a rule edit, not a file operation. If “remove” could
mean either, clarify before changing anything. A mark describes a path; it
never authorizes deletion.

## Find the host and rules

Confirm the host, account and absolute scan root. The CLI runs where invoked,
not on the host selected in the desktop app. Use `heft-agent` or the same
subcommands on `heft`. Check `heft-agent scan --help` for installed flags.

```sh
heft-agent --agent version
heft-agent scan "$root" --depth 2 --top 15
```

Choose a small root: depth limits the display, not the scan. For a read-only
review, check for an existing config first. `lenses` and routed scans create
starter rules if the default file is absent.

- macOS: `~/Library/Application Support/heft/lenses/config.yaml`
- Linux: `${XDG_CONFIG_HOME:-$HOME/.config}/heft/lenses/config.yaml`

The desktop uses its own Settings → `lenses_config_path` override, even when
viewing a remote scan. The CLI always uses its default. Check the active
file and its `home` (`~` in patterns) before editing. Rules can affect other
hosts with matching paths. For a custom file, use the desktop Lenses studio
and its scan audit; a CLI scan won't verify that file.

## Update a tag

Read the existing YAML. `lenses` lists dimensions and views, not patterns.
Use the configured names; these examples use the starter dimensions:

```sh
heft-agent lenses
heft-agent scan "$root" --lens-route Care,Material --json
heft-agent scan "$root" --lens-route Tool,Project --json
```

A tag is a **mark** in a **dimension**. Use Material for what the bytes are,
Tool for ownership, and Decision only for a choice the user made. Starter
Care derives from Material: Caches → Regenerable, Documents → Important.
Inspect `derive.from` and `derive.map` rather than adding rules to a derived
dimension. Never relabel something just to make it a cleanup candidate.

For example, to tag only Atlas's verified build output, append this one
pattern under the existing Material → marks → Build Artifacts list:

```yaml
- "~/Projects/atlas/out/**"
```

- Prefer a literal absolute path for one file. A directory match passes to
  descendants until overridden. `**/out/**` would match unrelated projects.
  At each path, exact matches win over `each`, then directory names, then
  globs. Check competing rules rather than relying on YAML order.
- To retag, move the specific pattern within the dimension. To untag, remove
  only that pattern. An inherited mark may reappear. If a shared rule would
  have to change, show the affected siblings and ask before widening scope.
- Preserve other patterns, policies, derived mappings and saved views. Save
  pending studio edits first. For file edits, keep a backup, avoid concurrent
  desktop saves, and review the diff. Never replace the file with defaults.
- Reload the edited rules. Run `heft-agent lenses` for the default file and
  repeat the relevant route on the same root, or re-audit in the studio.
  Check a target and an unchanged sibling, including derived Care. If the
  edit fails, revert just your change. Report old → new marks and any gaps.

## Review removal separately

1. Start a **live Disk scan** on the intended desktop host. Use Cleanup or
   the Regenerable Cleanup view to find candidates, not snapshots or Change
   Mode as proof of current contents. For suspected duplicates, run
   `heft-agent dupes "$root" --min-size 1048576 --json`. Verify identical
   contents, keep a named original and check for hard links and active uses.
2. Present each exact host and path, estimated bytes, owner, current use and
   recovery or rebuild step. Count nested paths once. Leave protected paths,
   uncertain ownership, active workloads and irreplaceable data alone.
3. Collect only reviewed items. Check **all** Collector entries for the
   active host, including earlier selections. Stop if unrelated items remain.
   Ask for explicit approval of the exact list **before** Move to Trash:
   local confirmation can be disabled. Recheck the host, paths and contents
   immediately before acting; rescan and ask again if anything changed.
4. Use the desktop **Move to Trash** action. If you can't operate the app,
   hand the list and steps to the user and report it as proposed, not done.
   Don't bypass a refusal with shell deletion, permanent deletion or raw RPC.
5. Check per-item outcomes and rescan the parent. Report moved, failed and
   unverified paths separately. Trash may still occupy disk space; don't
   empty it or claim the estimate as freed space. Restore from Trash on the
   same host if needed.

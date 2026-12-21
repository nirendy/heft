---
name: heft
description: Explore disk, CPU and memory by Lens, explain changes and resolve ambiguous groups with the user.
---

- On the target host, check `heft-agent lenses` and `snapshot list --resource disk`. Match host, root and time; CLI rules may differ from the desktop's custom file. Reuse `snapshot show ID --lens-route Project,Tool`. Only `snapshot save ROOT` for a missing baseline, known major change, substantial unexplained space shift or requested refresh. Age alone isn't evidence. Keep both IDs for `changes OLD NEW --metric all --lens-route Project,Tool`.
- `review --snapshot ID --setup` ranks gaps and conflicts. Inspect `--focus Project=` in `snapshot show`; a rollup isn't a rule. Check actual project boundaries. Ask one concrete question when ownership is unclear (e.g. “Group these worktrees under Hand, separately, or leave unassigned?”). Preview `tag` on an exact path; directory rules inherit. Verify the answer against the same ID before and after applying. Edit Material, not derived Care.
- Carry `--focus Project=Hand` across resources. `snapshot show live --resource cpu` or `memory` never scans disk. `snapshot save` without a path records both together. A quiet sample doesn't prove disuse.
- Snapshots can suggest cleanup, never authorize it. Verify live consumers and recovery before approved Trash; Trash doesn't free space.
- `review --snapshot ID --cold-days 30` ranks by modification age threshold, not disuse. Check live use, privacy and recovery. Only with approval add `--archive PATH --identity JSON --to NAME`; verified file bytes aren't metadata, encryption or freed space. Unknown private bytes aren't savings.

---
name: heft
description: Explore disk, CPU, memory and network by Lens, explain changes and resolve ambiguous groups with the user.
---

- Run `heft-agent` for a terminal overview. Bare `heft` opens the macOS app. Both accept `lenses` to list dimensions, marks and views. Names ignore case. Match host, root and time; CLI rules may differ from the desktop's custom file.
- `scan PATH`, `snapshot show ID|latest|live` and `changes OLD NEW` share `--lens-route Project,Tool`, `--view "regenerable cleanup"`, `--focus DIM=MARK` (`DIM=` for unmarked), `--depth`, `--top` and `--min-pct`. Text output folds small rows and prints paths you can pass to `tag`. `review` and `tag` print TOON tables; use `--json` only to parse.
- Reuse a saved disk snapshot. Only `snapshot save ROOT` for a missing baseline, known major change, substantial unexplained space shift or requested refresh. Age alone isn't evidence. Keep both IDs for `changes OLD NEW --metric all --lens-route Project,Tool`.
- `review --snapshot ID --setup` ranks gaps and conflicts. Inspect `--focus Project=` in `snapshot show`; a rollup isn't a rule. Check actual project boundaries. Ask one concrete question when ownership is unclear (e.g. “Group these worktrees under Hand, separately, or leave unassigned?”). Preview `tag` on an exact path; directory rules inherit. Verify the answer against the same ID before and after applying. Edit Material, not derived Care.
- One rule for a name used in many folders: put the bare name in the rules file, e.g. `Codex: [com.openai.codex*]`. `~/{repos,src}/**/target` matches that name only inside those folders. The most specific rule wins: exact path, name inside a folder, glob, bare name, longest prefix, then the `each` folder name. Derived dimensions use their own `marks` where the map has no answer.
- Carry `--focus Project=Hand` across resources. `snapshot show live --resource cpu`, `memory` or `network` never scans disk. CPU and network are short samples: percent of one core, and bytes per second. On Linux, network counts only your own programs' TCP. `snapshot save` without a path records all three. A quiet sample doesn't prove disuse.
- Snapshots can suggest cleanup, never authorize it. Verify live consumers and recovery before approved Trash; Trash doesn't free space.
- `review --snapshot ID --files` ranks allocation, not disuse. Check why a file exists (e.g. migration rollback), live use and recovery. Only with approval replace `--files` with `--archive PATH --identity TOKEN --to NAME`. Verified copies retain originals; unknown private bytes aren't savings.

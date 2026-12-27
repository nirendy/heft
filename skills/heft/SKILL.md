---
name: heft
description: Group disk, CPU and process memory, find Lens gaps and review cleanup on local or SSH hosts with Heft.
---

Run `heft-agent review --help` and `heft-agent tag --help` on the target host.
CLI rules default to that account's file, not the desktop's custom Lens file.

- `status --lens-route Tool,Workspace,Project --json` samples host processes without scanning. `scan ROOT --lens-route Tool,Workspace,Project --with-cpu --with-memory` joins the same metrics to allocated bytes under ROOT by mark, not by file access. Either flag works alone. Text shows the top groups per metric; JSON includes all groups.
- Coverage means **at least one requested mark**. Use `--lens-route Tool` for Tool alone. Null marks are unknown. Each classified fraction divides matched usage by all observed usage for that resource, excluding the collector. A null fraction means no observed weight or a resource not requested. Process counts include zero readings; positive counts are separate.
- Request exactly Tool, Workspace and Project in any order for separate attribution. Tool and Project omit `excluded_attribution_marks` (trimmed, case-insensitive). Their union counts each process once. A named runtime identifies a tool, not necessarily the project. Remaining weight splits into fallback marks (even with Workspace), Workspace alone, and no mark. Dimension totals overlap.
- One short sample after collector warm-up is not a trend. CPU sums finite positive process percentages (100% = one core), not idle capacity. Memory sums physical footprint when available, otherwise RSS, even for idle processes. Sums need not match host counters: inaccessible processes, shared pages and kernel usage are not reconciled. Zero CPU does not prove disuse.
- A directory mark inherits down the tree. Clearing its rule may reveal a parent mark. Edit Material, not derived Care.
- A snapshot can suggest candidates, never authorize removal. Check consumers and recovery before applying Trash to an approved path. Trashed bytes aren't freed space.

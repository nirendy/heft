---
name: heft
description: Tag disk usage, find Lens gaps and review cleanup on local or SSH hosts with Heft.
---

Run `heft-agent review --help` and `heft-agent tag --help` on the target host.
CLI rules default to that account's file, not the desktop's custom Lens file.
- `scan ROOT --lens-route Tool,Project --with-cpu` joins allocated bytes under ROOT with host-wide CPU by mark, not by file access. Zero CPU does not prove disuse.

- A directory mark inherits down the tree. Clearing its rule may reveal a parent mark. Edit Material, not derived Care.
- A snapshot can suggest candidates, never authorize removal. Check consumers and recovery before applying Trash to an approved path. Trashed bytes aren't freed space.

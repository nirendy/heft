---
name: heft
description: Tag disk usage, find Lens gaps and review cleanup on local or SSH hosts with Heft.
---

Run `heft-agent review --help` and `heft-agent tag --help` on the target host.
CLI rules default to that account's file, not the desktop's custom Lens file.

- A directory mark inherits down the tree. Clearing its rule may reveal a parent mark. Edit Material, not derived Care.
- A snapshot can suggest candidates, never authorize removal. Check consumers and recovery before applying Trash to an approved path. Trashed bytes aren't freed space.
- `review ROOT --cold-days 30` uses modification, not access. Check consumers; null private bytes mean unknown. Add `--archive PATH --identity JSON --to DIR` for a verified content copy on another volume. Metadata and cloud upload aren't verified; the original stays.

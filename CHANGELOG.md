# Changelog

What changed for people who use Heft. Versions follow [Semantic Versioning](https://semver.org): before 1.0, a new feature raises the middle number and a fix raises the last one.

## [Unreleased]

## [0.13.3] - 2026-12-30

### Fixed

- Heft removes its menu bar meters when macOS announces that the app will quit. This reduces the chance of an immediate restart during an update.

## [0.13.2] - 2026-12-30

### Fixed

- Press Up on the first item to select the last, or Down on the last to select the first. This works in Table, Treemap, Sunburst and Sankey. K and J do the same.

## [0.13.1] - 2026-12-30

### Fixed

- Use the same arrow keys in Table, Treemap, Sunburst and Sankey. Up and Down select items. Right enters a folder or group. Left, Backspace or Command-Up returns to its parent.
- Press Space to expand or collapse a table row in place. Escape clears selection. Right no longer launches files or apps. Use Return to open a selected file.

## [0.13.0] - 2026-12-30

### Added

- Choose **Sankey** on Disk, CPU, Memory or Network to see how each group divides into smaller groups. Wider bands show larger shares of the total. Hover over a band to trace its path. Open a group for more detail.
- Use Sankey in Disk Cleanup or set it as the default Disk chart.

## [0.12.0] - 2026-12-30

### Changed

- Choose how to group CPU, memory and network use once for the table, treemap and sunburst. Start with applications or choose individual processes, parent processes or matching names. Add lens dimensions above those groups.
- Expand groups in the same sortable table. Saved layouts keep the first visible table and its grouping when several old tables were open. On Disk, the folder tree is now called Table.

## [0.11.0] - 2026-12-30

### Added

- **The Overview starts with what needs attention.** One line for each problem: CPU or memory over your limit, a disk that is almost full, a low battery or an old Heft agent. The line says since when, what is usual at this hour and which apps use most, with a button that opens the right page. When all is well, it says so.
- **See which disks grew.** For each host with two saved scans of the same folder, the Overview shows the growth. Click it to see what changed.
- **Open Cleanup from the Overview** for each host with space you can free.

### Changed

- **The Overview shows one row for each host,** with disk, CPU, memory, network and battery side by side, in the groups of your sidebar. Click a value to open its page. Point at a disk to see the other volumes, and at a name to see the connection and saved snapshots.
- **A host that stops answering is easy to see.** Its dot in the sidebar turns orange, and the Overview says **Can't connect** and no longer counts it as live.

### Removed

- The totals and averages over all hosts, and the large CPU, memory and network charts of each host on the Overview. The charts are on the page of each host.

## [0.10.0] - 2026-12-30

### Added

- **Edit everything on the Lenses page.** Click a name, question or rule to change it. Heft saves it when you leave the field, and **Escape** drops the change. When you rename a lens or a mark, your saved views, columns and the lenses that follow it use the new name.
- **Choose where a lens is used and what it follows.** Tick Disk, CPU, Memory or Network. When a lens follows another one, such as **Activity**, which follows **Tool**, each mark lists its Tool marks. Move them between marks or add more.
- **Find a mark or rule in a lens, or type a path.** For a path, Heft shows the mark and the deciding rule for each lens that is used for Disk.

### Changed

- **The Lenses page is the same for all hosts.** It no longer reads one computer. The share without a mark is on the Disk, CPU, Memory and Network page of each host. Folders that match two marks are on Disk, under **Filter**.

### Removed

- The coverage audit and the rule tester on the Lenses page. Use the **unmarked** button on the page of a resource, and type a path on the Lenses page.

## [0.9.0] - 2026-12-30

### Added

- **See and fill what your lenses miss on Disk, CPU, Memory and Network.** When you group by a lens, a button shows how much has no mark, such as **26% unmarked**. Click it to show only those items. **Group by** now shows how much each lens marks on CPU, Memory and Network too. On Disk, **Filter** lists the folders that match two marks of one lens.
- **Edit the rule when you mark an item.** Choose **This path**, **Same name anywhere** or write your own rule. If the rule would not mark the item, Heft says so and saves nothing.

### Changed

- **Mark items with a lens that follows another one**, such as **Activity**, which follows **Tool**. The menu used to offer only the marks of Tool. Now you can choose what a Tool mark means in Activity, or change the Tool mark instead.

## [0.8.0] - 2026-12-30

### Added

- Add the current folder to **Favorites** or remove a favorite from the menu. Each host starts with its former **Places**. Check each folder’s scanned size and change since the previous saved scan. During a scan, the menu shows sizes without changes.
- Arrange **Views** separately for Disk, CPU, Memory and Network. Click a view to show or hide it. Drag its button to move it or drag a divider to resize it. Press **V** to focus the next open view. With one Disk view, **V** cycles through the layouts.
- Expand folders in Disk **Tree** before you scan. Tree replaces Disk **List** and keeps its columns, sorting and keyboard controls. If you used both tables, Heft keeps one Tree.
- When you search in Disk **Tree**, parent folders stay visible above matching files. **Select All** and **Shift** ranges select only matches.
- Live sunbursts and treemaps show idle CPU, available memory or free disk space by default. Disk charts show free space only at the volume root. Use the checkbox above the chart to hide it. Heft remembers your choice separately for each resource.
- The sidebar shows each host’s battery level. Heft warns at 20% or less until charging starts, even when plugged in. Change the percentage in Settings → **Telemetry & Alerts**. It also applies to connected devices. On Macs, a red BATT reading appears for hosts you follow in the menu bar.
- Choose how the menu bar shows your other hosts in Settings → **Menu bar** → **Other hosts look like**: the full name on top of its readings, the name beside them, a badge with two letters, a symbol for the machine, one stack for all hosts, a ring for each host, or a badge that opens when a reading appears or turns red. The name is now on top, which usually takes less room. Choose **Name beside** for the former look.
- A host shows **Old agent** when Heft can't update the helper there, with the reason. Such a host may send fewer readings, which used to look as if it had none.
- **Manage the helpers on your hosts** in Settings → **Hosts & SSH**. Each host shows whether its helper is up to date, old or missing, and why an update failed, with a button to check, update or install it. **Update all agents** replaces every old one at once, and leaves hosts without a helper as they are.
- **GPU on every host that has one.** Heft used to show only Apple and AMD GPUs. It now lists each Intel, AMD and NVIDIA GPU by name with its usage, memory and temperature, as far as its driver reports them. A host with several GPUs shows a line for each and the busiest one on top. In the menu bar panel, the name of the busiest one is under the ring. A GPU that is asleep or doesn't respond says so, and Heft doesn't wake one that is asleep.
- **Choose which readings the sidebar shows for each host.** Click **…** beside a host, or right-click its name, and pick from Disk, CPU, Memory, Network, Battery and GPU. **Use for all hosts** copies the choice. Hidden Disk, CPU, Memory and Battery still appear when they reach their alert limit.
- **Battery and GPU have their own pages.** Click the battery in the sidebar, or the Battery or GPU card on the page of a host.

### Changed

- **The sidebar shows the readings of a host on one line** instead of one row each. Hover over a reading for its name and full value. **HOSTS** is now a title. To open Settings → **Hosts & SSH** from the sidebar, use **…** beside a host.
- **Disk → Cleanup** highlights items selected by the cleanup lens inside their folders in Tree, Sunburst and Treemap. Move safe items to Trash and watch the remaining sizes and counts fall as each move succeeds.
- **Disk, CPU, Memory and Network use the same page order.** The history graph or scan timeline is at the top, above the current readings. **Group by**, **Saved Views** and **Views** come next and share one row when space permits. Search, **Refresh** and **Columns** are on the right, just above the results.
- Watch folder sizes and charts grow during a local disk scan, including when you rescan a subfolder. If a full rescan fails or you cancel it, you can still inspect the previous sizes. Cleanup needs a fresh scan.
- Sunburst and Treemap keep visible items in order and use consistent colors as disk, CPU and memory values change. Hover over an item to see its details immediately.
- The charts on the overview are the same charts as on the page of a host. Hover them to read the time and value. **Network** shows download and upload as two lines instead of their sum.
- **The disk time bar takes one row until it has something to plot.** Details about a scan or a comparison now show in that row, with the result first, so the page no longer moves down when you select a scan. In a narrow page the buttons for the time range get a row of their own.
- Titles, removable chips, notices and rows you can pick look the same wherever they appear. For example, the folders and marks in **Favorites** and **Filter** have the outline of the main sidebar. Screen readers name them now, and they show an outline when you reach them with **Tab**. The notice about a changed lens file has a coloured background.

### Fixed

- **Scan and save** scans the folder you are viewing, even if the previous scan started elsewhere. Remote scans show growing folder sizes when the agent sends previews.
- **Cleanup** checks the restored scan when a new scan fails or you cancel it. After Heft opens a saved scan at startup, removing files updates **Favorites** and folder sizes without changing the saved scan.
- Process charts and tables now share search, selection and opened groups. Each resource keeps its own filters. Click a panel to use the arrow keys there. In either chart, press Enter to open a group and Backspace or Escape to go up. Treemaps also have an **Up** button.
- Open **Favorites** or **Filter** above the Disk tree. When you drag a file, the sidebar shows marks. Release on a mark to apply it. Release inside the table to cancel.
- Opening a saved process view with grouping shows **Groups** when no chart or group list is open. Use the arrow keys to browse the groups.
- Text on the main and delete buttons is easy to read in every theme. In the dark themes it was white on a pale colour, worst in Nord and Midnight Neon.
- Press **/** on Disk to search without adding a slash to the text. The key now also reaches the search field in process **Cleanup**.
- Screen readers now name sidebar rows, buttons with an icon and the switches in Settings. **Tab** outlines the button it reaches. Buttons with and without an icon look the same.
- Shortcuts are named for the computer you use, such as Ctrl+K on Linux and ⌘K on a Mac. Linux showed Mac keys.
- The inspector hides when the window is too narrow for the page beside it. In a small window it used to push controls onto each other and squeeze the file list to nothing. Your own choice to show or hide it holds at any width.
- Messages and dialogs name a host the way the sidebar does. Some used Heft's internal name for it, such as 'local'.
- Heft asks before it deletes a lens or a mark, and names what stops working with it. With auto-save on, changes on the **Lenses** page are saved at once. They used to wait until your next mark, which saved a deletion you never confirmed.
- The page of a host has no empty row above its cards when there is no time range to choose.
- Dialogs hold the page behind them still. You could click through **Add SSH Host**, open a second dialog on top of it, or change page from the keyboard. **Escape** or a click outside now closes any dialog, and the first field is ready for typing.
- While a menu is open, its keys no longer reach the page behind it. **J**, **K**, the arrows, **Enter** and **Escape** used to move the selection or the chart on the CPU, memory and network pages.
- The main button in a dialog is off until it can work, with the reason beside it, such as a port that isn't a number or a name already in use. It used to do nothing, or save the host without the port you typed.
- Page titles are the same size on every page, with the same gap below. In a narrow page a long host name is cut short, so that the page name and the buttons beside it stay in view. The three cards at the top of **Overview** line up.
- In Settings, the **Archive destinations** card lines up with the cards above it and shows its errors in red. The theme tiles are all the same size, and the version number stays on one line.
- The host dashboard marks a filling disk the way the sidebar does: amber from 85% used and red from 95%. It used to turn amber at 90% and never red.
- Arrows such as ◀, ▲ and → show on Linux computers without fontconfig. They were empty boxes.
- **Disk → Cleanup:** Long paths no longer run over their size and button. Each row starts with the file or folder name, and pointing at it shows the full path. The category with the most space that is safe to clean up comes first, and **Collect all safe** and **Collect safe** say how much they collect.
- **Disk → Cleanup** no longer offers actions that always fail. **Collect** is off, with the reason, for protected files and before a scan. Other hosts have a note in place of the buttons.
- Cleanup says so when there is nothing to clean up. It used to ask for a scan you had already run.
- Everything that adds to the Collector is now called **Collect**. It was also called Stage.
- **Right-clicking a chart on the disk page opens the same menu as the list.** It now has **Move to Trash** and **Show only**, and **Open** goes into the folder in Heft instead of opening your file manager.
- **Moving a folder to the Trash from a filtered or grouped view says what goes.** Heft used to show only the part that matched, such as 16 MiB of a 33 MiB cache folder, and then moved the whole folder. It now shows the size of the whole folder and how much the filter hides, and always asks first, even with **Confirm before moving to Trash** off.
- **Move to Trash** and **Collect for cleanup** are off for items that Heft protects. Point at the button to see why. They used to look available and then fail. The Trash shortcut does nothing while you look at an earlier scan.
- **Sunburst:** Names sit inside their own slice. The rings fill the chart when a folder has fewer than five levels. The size fits in the middle circle, and selecting the circle goes up a folder in Browse. It used to light up and do nothing.
- Pointing at a slice or tile of a chart shows its whole name and path. The chart's edge used to cut them off.
- The disk list no longer cuts columns off at its right edge. Name and size come first, then the date and as many lens columns as fit. **Columns** dims the ones that need a wider list, and says what each lens answers.
- The disk chart keeps its share of the page when you resize the window. It used to stay at its first width.
- The split button of the disk page shows or hides the list with the chart. It replaces the second **List** button and stays in place, so the other view buttons no longer move when you click them. When there is too little room for both side by side, the chart goes below the list. The list no longer repeats the button of the chart to scan a folder.
- The storage and memory bars on the overview, and the volume bars in the menu bar **Disk** panel, are as thin as the bars on the page of a host and use the color of the resource. They used to fade from blue to purple.
- The menu bar panels line up with each other. **Battery** and **GPU** show the charge or use as a ring, like the other panels. **Memory** shows used memory and swap once, and **Network** draws its charts like the rest.
- A long processor name no longer hides its own label on the host page, and the memory card uses its full width when it has one reading. The overview no longer flashes an old **Top** list of processes.
- **Split** on the CPU, memory and network pages fits in the window, with two equal sides and one menu for the view on the right. Each side shows the name and the resource of the page. Turn Split off for the other columns.
- In a narrow window, the filter, the view buttons and **Columns** of the disk page move to their own row. They used to cover the folder path and push the page off its left edge.
- You can click the name field in **Saved Views**, in the mark editor and in the menu of a saved scan. The click used to close them, and what you typed ran shortcuts instead.
- **Group by** is one menu in which you can choose several lenses. It stays open, and says what each lens answers and, on Disk, how much of the scan it marks. Each group is a button you can click to swap it for another lens, move it or remove it. A group you open is shown once, in its own place, and grouping no longer pushes the page down.
- **Saved Views** lists only the views for the page you are on. It keeps the view's name while you change the groups and marks it as edited, so you can update, rename or delete that view. A name that is taken is no longer replaced without asking.
- Disk, CPU, Memory and Network each keep their own grouping. Grouping Disk used to change the CPU page, and clearing the groups there cleared Disk too. **By Multi-Lens** now shows the groups it uses under **Group by**, and layouts that don't use them show them dimmed.
- **Duplicate scan minimum file size** in Settings now decides which files a duplicate scan on the Cleanup page compares. The scan always used 64 KiB before.
- **Duplicate Files** says first how much space is wasted, so a narrow page still shows it. With one group of copies there is one button to collect them.
- **Large Files** on the Cleanup page stays quick after a scan of many files. It used to sort every scanned file each time the window was drawn.
- The disk Cleanup page uses the whole width. An empty inspector beside it asked you to scan a folder, even after a scan.
- Searching for files in the command palette stays quick after a scan of many files. It used to read every scanned path again each time the window was drawn.
- The command palette always keeps rows for matching files, says how many more matches there are, and says when nothing matches. Commands could hide every file before.
- A long host name in the sidebar ends in "…" and shows in full when you point at it.
- On the CPU, memory and network pages, the process list stays where it is when you pick a past time. The card above it now says which time you see and how much was used then, with **Back to now** next to it.
- Browse and the live resource pages leave more room for files and processes.
- Fan speed now shows for Apple laptops that run Linux.
- **Battery** in the sidebar marks its row and scrolls to the battery card. In a small window the card stayed below the visible part of the page, so a click seemed to do nothing. Opening Heft from the menu bar’s GPU or battery panel also goes to that card.
- Heft updates its helper on a host whenever the app carries a different one. It used to wait for a new version number, so builds between versions kept getting old readings.
- The number above the CPU, memory and network charts is the current reading, the same as in the sidebar and in the card below. It used to be the average of the last minute or five minutes. The load average shows once on the CPU page instead of twice.
- When Heft starts, it updates the helper on each host it has used before. You no longer need to open each one. A host that was offline is checked when it answers again. Turn off **Keep agents up to date** to update them yourself.
- In a narrow window, the CPU, memory and network pages no longer draw things over each other. The reading above the chart always shows its whole value and moves to its own line when there is no room beside the time buttons, the search field moves to a second line instead of going under **Columns**, and the CPU core boxes use more rows instead of running off the card.
- A host that can't be reached says why, with a **Try again** button. Its pages used to show **Sampling…** for as long as you waited.
- On the overview, a host Heft has not contacted yet takes one short row with **Connect & Poll**. It used to show three empty charts that said **Collecting samples…**.
- The **Live** view of CPU, memory and network scrolls when the window is too short for it. On a computer with many cores, a small window cut off the end of the process list, with its **Terminate** and **Force Kill** buttons.
- The frame of a page fills the window, even when there is little to show. On **Duplicate Files** it was a thin strip until you ran a scan.
- Settings no longer puts `ssh:` before the name of a host you removed, under **Storage & Snapshots** and **Hidden hosts**.
- **Terminate** and **Force Kill** stay on screen on every row of the Cleanup page. A process with a long path used to push them off the edge, or write its path over the readings.
- The **Lenses** page fits a narrow window. The third column used to run past the edge, and a long rule pushed its × out of reach. The boxes you drop unmarked items on now fill the card.
- You can mark a process in the inspector, as you can a file. Selecting a group on Disk shows that group there, not the folder around it.

## [0.7.0] - 2026-12-28

### Added

- **A time bar on the disk page.** It shows free space over time, minute by minute for the past year, with a dot for each saved scan. Click a dot to open that scan. Drag from one dot to another, or use **Compare with…**, to see which folders grew and shrank. The folder, lenses and chart stay as they were. Heft suggests a new scan when free space moves by 10 GiB or more, and never starts one by itself.
- **See and choose how much data Heft saves.** Settings → **Storage & Snapshots** shows the size of disk scans, CPU and memory snapshots and free space history now, for each host, and what they will take in a year. The estimate follows your choices as you change them. Choose how long to keep each kind. **Keep fewer with age** keeps all snapshots from the last week, then one a day, one a week and one a month. Heft keeps all snapshots until you choose, and asks before a choice deletes anything. Pinned snapshots and the latest of each folder always stay. If you change the snapshots folder, the new folder starts by keeping everything.
- **A time bar on the CPU, memory and network pages.** Heft now saves which apps used what, by the minute for 2 weeks and by the hour for a year, for each host while Heft is open. The bar shows the last 5 minutes up to a year. The grey area is what is usual for each time of day. Heft marks times above it and names the app behind each, and it lists apps that have grown over the past week. Click a time, or drag over a stretch, to see which apps were in use and how that differs from the same time on other days. Lens charts are red where use grew and blue where it shrank.
- **Average: off, 1 min or 5 min** on the same pages smooths the line, the numbers and the process list. A faint line still shows short spikes.
- Storage settings show the size of this history and let you keep it for a year, 3 months or a month.

### Removed

- Heft no longer has a hub. The `serve`, `drift` and `history` commands are gone, with their recorded history and webhook alerts. So are `--hub`, `HEFT_HUB_URL`, `status --live`, and `--host` on `status`, `lenses` and `snapshot list`. The app still reads other hosts over SSH, and ignores `hub_url` in your settings.

### Changed

- The network page shows received and sent together in one line, with both numbers above it.
- The CPU, memory and network pages no longer have a row of saved snapshots or a Changes page. The time bar replaces both. Saved snapshots stay on disk, and `heft changes` still compares them. The window now saves disk scans only.
- Comparing disk scans happens in Browse instead of a separate Changes page. It works between a scan of the whole disk and a scan of one folder.

- Menu bar panels close when you click their meter again. Drag a panel by its title to keep it open anywhere; it returns to its meter the next time you open it. Each panel can switch resource, list use by any lens instead of by app and change its own menu bar limit.

- Choose the tabs of the menu bar panels in Settings → **Menu bar**, once for all hosts. GPU and Battery are new tabs, shown when the host reports them. Battery also lists the charge of connected devices.

- A host's dashboard is now one page with a card for each resource. Every card shows live use, what makes it up, related temperatures and the busiest apps. Click the title or chart to open that resource, or click an app to find its processes. GPU, battery and connected device charge appear only on hosts that report them.

- The CPU, memory and network pages show the same readings under the time bar. The Disk page shows free space and current transfer rates.

- A host's menu bar meters and the Settings sections now sit at the top of the page instead of in a side column or under the host card. The Inspector toggle is at the top right of every resource page.

- Filter processes by CPU, memory, parent, user, state or regular expression and choose a Unix signal from a process menu. Inspect a process for its parent, runtime, CPU history and disk activity. Live history shares repeated paths and Heft samples app network traffic less often.

- CPU, RAM and disk menu bar panels now show usage rings, recent activity and the busiest apps. Supported hosts also report CPU time by type, memory composition and disk transfer rates. The panels use the same units and resource colors as the window.

- Heft now picks up changes to marks, rules and saved views without **Apply & Reload**. If you have unsaved edits, Heft asks which version to keep. ([#36](https://github.com/nirendy/heft/pull/36))

### Fixed

- Memory on macOS now includes processes owned by the system and other users, such as WindowServer. macOS hid them from Heft, so they were missing from the busiest apps.

- A disk mounted in two places, such as the macOS system and data volumes, is listed once.

- Web views and helpers count toward the app they work for instead of appearing as `com.apple.WebKit.WebContent`.

- Memory pressure shows the same percentage as other monitors. Heft used to show its inverse, the share still available.

- Snapshot comparisons show process changes only for resources both snapshots recorded.
- On Linux, app CPU was several times too high when Heft took quick readings between full ones.
- When two SSH names lead to the same machine, Heft now watches it with one helper instead of one for each name.
- Heft deletes helpers left by its older versions when it connects to a host. Each took about 12 MB. Helpers still in use stay.
- In Browse, comparing two saved scans no longer reports small items as added or removed when Heft had only grouped them differently.
- Whole-disk scans of a Mac saved before Heft 0.4.0 no longer count your files twice. Heft corrects them when you open them.

## [0.6.0] - 2026-12-26

### Added

- Downloads for every version: `Heft.dmg` for macOS on Apple silicon and Intel, and `heft-agent` for macOS and Linux.
- The macOS download carries the helper for every kind of host, so connecting to a server no longer needs Rust or a cross-build.
- Settings shows the version you are running, with a link to what changed.
- This changelog.

## [0.5.0] - 2026-12-25

### Added

- **Network is a resource like disk, CPU and memory.** It has its own page showing which program uses how much, and works with lenses, snapshots, comparison and `--resource network`. ([#27](https://github.com/nirendy/heft/pull/27))
- The network pop-up in the menu bar lists the apps using the most.

### Changed

- The <kbd>5</kbd> key opens Network. Lenses and Settings moved to <kbd>6</kbd> and <kbd>7</kbd>.
- `--json` trees say `"unit": "bytes"` instead of `"is_byte_unit": true`.
- Each program has its own folder in `apps/`. ([#24](https://github.com/nirendy/heft/pull/24))

## [0.4.0] - 2026-12-25

Everything since 0.3.0, which had kept its number through many changes.

### Added

- **Meters in the macOS menu bar for any host.** Each can be off, always there, or there only above a limit. ([#23](https://github.com/nirendy/heft/pull/23))
- **One Browse page for every host.** Folders are read live, and lenses work while you navigate. ([#17](https://github.com/nirendy/heft/pull/17), [#19](https://github.com/nirendy/heft/pull/19))
- **A process table** that sorts, updates by itself, and groups helpers under their app. ([#16](https://github.com/nirendy/heft/pull/16))
- <kbd>⌘Z</kbd> puts back what Heft moved to the Trash. ([#18](https://github.com/nirendy/heft/pull/18))
- Reopen saved disk captures, and explore CPU and memory through the same lenses. ([#9](https://github.com/nirendy/heft/pull/9))
- Copy reviewed files to another volume or an rclone remote, and verify the copy. ([#7](https://github.com/nirendy/heft/pull/7))
- Hide, restore and group hosts. ([#13](https://github.com/nirendy/heft/pull/13))
- An icon, a README and the MIT license. ([#21](https://github.com/nirendy/heft/pull/21), [#22](https://github.com/nirendy/heft/pull/22))

### Changed

- The Linux helper runs on any distribution. A host with an older helper can still be read while the new one is on its way.
- One reading of a host now serves both the window and the menu bar.

### Fixed

- Lens names with a typo are refused instead of silently matching nothing, disk space is counted once, and large scans use less memory. ([#14](https://github.com/nirendy/heft/pull/14))
- "Stage All Safe" no longer stages items that need a check first. ([#15](https://github.com/nirendy/heft/pull/15))
- The chart follows you when you switch hosts. ([#20](https://github.com/nirendy/heft/pull/20))
- A scan ends when its host goes away. ([#11](https://github.com/nirendy/heft/pull/11))

### Security

- Heft no longer removes files on other hosts. ([#15](https://github.com/nirendy/heft/pull/15))

## [0.3.0] - 2026-12-18

### Added

- `heft review` ranks what to clean up, and `heft tag` previews and saves a lens rule. ([#4](https://github.com/nirendy/heft/pull/4))

### Security

- Before removing a file, Heft checks that it is still the one you saw in the scan. ([#5](https://github.com/nirendy/heft/pull/5))

## [0.2.0] - 2026-12-18

### Security

- After a failed or cancelled scan, old results can no longer be used for cleanup. ([#2](https://github.com/nirendy/heft/pull/2))

## [0.1.0] - 2026-12-18

- First version: scan and compare disk use, see CPU and memory, group everything by lens, and connect to other hosts over SSH.

[Unreleased]: https://github.com/nirendy/heft/commits/main
[0.13.3]: https://github.com/nirendy/heft/releases/tag/v0.13.3
[0.13.2]: https://github.com/nirendy/heft/releases/tag/v0.13.2
[0.13.1]: https://github.com/nirendy/heft/releases/tag/v0.13.1
[0.13.0]: https://github.com/nirendy/heft/releases/tag/v0.13.0
[0.12.0]: https://github.com/nirendy/heft/releases/tag/v0.12.0
[0.11.0]: https://github.com/nirendy/heft/releases/tag/v0.11.0
[0.10.0]: https://github.com/nirendy/heft/releases/tag/v0.10.0
[0.9.0]: https://github.com/nirendy/heft/releases/tag/v0.9.0
[0.8.0]: https://github.com/nirendy/heft/releases/tag/v0.8.0
[0.7.0]: https://github.com/nirendy/heft/releases/tag/v0.7.0
[0.6.0]: https://github.com/nirendy/heft/releases/tag/v0.6.0
[0.5.0]: https://github.com/nirendy/heft/compare/1ce6de1...b53c955
[0.4.0]: https://github.com/nirendy/heft/compare/e3435d5...1ce6de1
[0.3.0]: https://github.com/nirendy/heft/compare/2ec1366...e3435d5
[0.2.0]: https://github.com/nirendy/heft/compare/1f7e023...2ec1366
[0.1.0]: https://github.com/nirendy/heft/commit/1f7e023

# Phase 4 review (visual pass, 2026-11-28)

**How this was done, and what it can't tell you.** Computer use was not available, so nobody clicked through the real window. I looked at headless `--snapshot` PNGs (a 5-pane mix of terminals + Processes + CPU, and the theme drawer over a CPU widget). Anything interactive (hover lag, scrolling, ⌘W, the git↔terminal link, plugin panes live) was **not** re-tested here; your own findings on hover lag are already fixed (see FEATURES §17). Also, `--exit-after` did not fire in this run (processes sat idle at 0% CPU until killed), which matches the "screen locked / window occluded → timers don't run" caveat in CLAUDE.md, so `--stats` timing numbers were not collected. Six-widget and git snapshots timed out for the same reason.

Each issue lists 2–3 ways to fix it, cheapest first. Nothing below is implemented.

## 1. Processes table is cramped and truncates its values
Seen: in a pane ~420 px wide the columns read `17…`, `263.…`, `6.0 …`: the numbers lose their unit and the cpu value is unreadable. Every row shows the same `17…`.
- **A. Give numbers priority:** size the process column to the leftover width and never truncate the cpu/mem columns (right-aligned, fixed 6 / 8 cells); only the name ellipsizes. Cheapest, no layout change.
- **B. Drop columns by width:** below ~36 cells show name + cpu only; mem appears when there is room.
- **C. Compact units:** `263M`, `6M`, `17%` instead of `263.4 MB`; combine with A.
Also check whether all rows really have the same cpu (first sample is 0 until two refreshes) and show `–` until the second sample.

## 2. Sparkline with few samples draws fat blocks
Seen: right after opening, the CPU chart is 4 wide bars and looks broken for the first ~2 minutes (ring holds 120 points).
- **A. Fixed bar width, right-aligned history:** each sample is always the same pixel width, new data scrolls in from the right, empty space on the left stays blank.
- **B. Backfill from the last known sample:** seed the ring with the first value so it's a flat line instead of a spike.
- **C. Switch to a line/area under ~30 samples.**

## 3. Low contrast on unfocused widget chrome and the rail
Seen: rail labels (`term`, `cpu`, `mem`…, `theme`) and the magnify/close icons on widget headers are dim against the sunset gradient; on the lighter bottom of the gradient they nearly disappear.
- **A. Raise the dim tone for chrome** (rail labels, header icons) to the `text` colour at ~70% rather than ~40% opacity.
- **B. Rail gets its own tinted backing** (same glass tint as panes, ~25% opacity) so contrast no longer depends on the wallpaper.
- **C. Make the labels' contrast a theme field** (`rail_text`), default higher. Heavier: touches config and the theme drawer.

## 4. Theme drawer covers the pane it is changing
Seen: the drawer is ~640 px wide and hides the right half of the window, including the CPU widget whose look you are tuning.
- **A. Narrower drawer** (~420 px) with two columns of sliders dropped to one section at a time (collapsible sections).
- **B. Make the drawer translucent** (≈70% opacity) so the live preview is visible behind it.
- **C. Dock it as a rail-adjacent column that shrinks the pane area** instead of overlaying. Biggest change; panes re-layout while dragging sliders, which costs frames.

## 5. Tab title does not match what is in the tab
Seen: a tab of three terminals + two widgets is titled `CPU` (the focused widget).
- **A. Title from the first terminal** (`zsh ~`) whenever the tab has one; widgets name the tab only when there is no terminal.
- **B. Show a summary** like `zsh ~ +2` (terminals + widget count).
- **C. Keep as is** but let the user rename a tab (double-click).

## 6. Widgets in a 1×1 grid with many terminals feel crowded
Seen: with 5 panes, the two small panes on the right are ~190 px tall; the Processes pane shows 4 rows and the CPU pane only a header, a number and a sliver of chart.
- **A. Minimum widget height:** when a split would go below ~8 text rows, split the other axis instead (or refuse and toast).
- **B. Collapse to a header-only strip** (like a title bar showing `CPU 24%`) when too short. Cheap to draw and useful as a glanceable pane.
- **C. Auto-magnify on hover-hold** — no; extra motion, and costs frames. Listed only to reject.

## 7. Rail: the `demo` plugin button sits under the built-ins with no separator
Seen: `term cpu mem net procs git clock demo` is a flat list; nothing tells built-ins from plugins, and with more plugins the rail will clip (§17 item 1).
- **A. A thin divider** between built-ins and plugins.
- **B. Plugins show their own icon** from `plugin.toml` (already in the manifest?) instead of the diamond default.
- **C. Collapse plugins behind one `plugins ▾` button** that opens the palette's plugin list. Needs the palette slice.

## Not checked (needs a real session)
Hover popup latency after the fix, scroll feel in Processes, git widget following the terminal, ⌘W/restore, crash view, hot reload, wheel on plugin panes, and the idle CPU in a visible state. Please re-run `scripts/measure.sh widgets` with the screen unlocked if you want those numbers refreshed.

## Status (implemented after your choices)
1 C (+A) · 2 A · 3 C (`chrome_text`) · 4 A+B (folding sections, `drawer_opacity`; the drawer was already narrow) · 5 B + working rename · 6 B · 7 A+B. Details: FEATURES §17 item 11. Checked with snapshots and `cargo test --workspace`; not re-checked by hand: rename typing feel, drawer translucency on a bright wallpaper, strips in a wide window.

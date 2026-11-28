# Hands-on UI review (computer use, 2026-11-28)

**How this was done.** I clicked and typed through the running release build (`target/release/tblocked`, built 18:06, branch `phase-4`) with computer use. I worked in your 7-pane `~/Public` tab, plus a CPU, git and `demo` widget and a second tab that I opened and closed again. To make the window reachable I wrapped the same binary in `target/tblocked.app` (bundle id `dev.kjof.tblocked`). It sits in `target/`, which is git-ignored, so you can delete it whenever you like.

**What this can't tell you.** Screenshots arrive about 100–200 ms apart, so I can see *whether* something reacts, not whether it hits 120 fps. Background control also can't hover, so tooltips and hover states are untested. Contrast ratios come from JPEG screenshots, so treat them as approximate (anti-aliasing makes them read slightly low).

**Side effects.** I set the drawer's pane `opacity` to 30% and back to 66%. The drawer writes to `~/.config/tblocked/config.toml`, so that file was rewritten with the same value. In pane 2 I ran `sleep 2` / `echo typed-ahead`, and in pane 1 I ran `ls`, `seq 1 2000` and `false`. I left everything else as I found it.

Each issue gets a **Theme?** line. It says whether you can already fix the issue yourself from `theme` / `config.toml` (a user preference) or whether it's a UI problem. Options are listed cheapest first, and any resource cost is flagged.

---

## Snappiness and animation: overall fine
- Every click and key reacted by the next screenshot: rail buttons, splits, close, ⌘T / ⌘W, ⌘F, the drawer, the fold row. Closing a widget gave its space back exactly (FEATURES §2 rule holds).
- Magnify grows from the slot as specced. Esc and close restore cleanly.
- Dragging a drawer slider repaints the panes live.
- In the Processes widget, tblocked itself read 2–4% CPU and 117 → 129 MB during the session (busy, not idle: 3 widgets refreshing plus my input). For a real idle number, run `scripts/measure.sh` with the screen unlocked.

So there's nothing here I'd call sluggish. The problems below are about **layout, contrast and missing features**.

---

## 1. Processes can't be sorted, and the list order jumps every refresh  *(feature gap; your note)*
Seen: clicking the `cpu` / `mem` headers does nothing. In code, `processes_view` (`crates/tb-widgets/src/lib.rs`) always runs `sort_by(cpu)` and then `take(12)`. Because the top rows trade places by 1–2% every second, the order keeps reshuffling (I watched `Claude Helper`, `MTLCompilerService` and `Wave Helper` swap on every screenshot). That makes a row hard to keep your eye on.
**Theme?** No.
- **A. Clickable column headers.** Click `process` / `cpu` / `mem` to sort by it, click again to reverse; a ▾/▴ marks the active column. Remember the choice per pane (session restore already keeps pane state). Keyboard: `s` cycles the sort key while the widget has focus. This needs `ViewNode::Table` to report header clicks, or the built-in to handle them itself. Doing it in the view schema means plugin tables get sorting for free, which helps agent-written plugins. No resource cost.
- **B. Steadier ordering.** Re-rank at most every 3 s, or only swap two rows when they differ by more than ~2 points (hysteresis). The values still update every tick. Cheap.
- **C. Do both, and add a `pid` column** (shown when there's room, per the old 1B width rule). That lays the groundwork for a later "kill" row action through `Table.actions`.

## 2. Processes ignores the space it has
Seen: always 12 rows. In a short pane the 12th row is cut off halfway (`com.apple.Virtualization.VirtualMachine` clipped at the bottom). Magnified, it shows 12 rows and roughly 75% of the modal is empty, with a ~600 px gap between the name and the numbers.
**Theme?** No.
- **A. Rows = whatever fits,** and only whole rows. Never draw a half row; drop the last one instead.
- **B. Scrollable list.** Show the top N that fit, and let the wheel scroll through the rest (the sorted vector already exists, so this is cheap).
- **C. Cap the table's width in wide panes** (~70 cells) so the numbers sit next to the names, or right-align the whole table group. Pairs with A.
Cost note: sysinfo already walks every process each tick. Showing more rows doesn't change that, but if you ever want it cheaper, refresh processes every 2 s instead of 1 s while the widget isn't focused.

## 3. Typing while a command runs ends up in the wrong place  *(HANDOVER risk, now visible)*
Seen, twice:
- `sleep 2`, then I typed `echo typed-ahead` ↩. The text was echoed into the **sleep block's output** (its header says `1 line`). zsh then ran it, but the new block's header shows an **empty command** (`❯` with nothing after it).
- `ls -la /usr/bin | head -40`, then I typed `seq 1 2000` ↩ quickly. It was echoed into the ls output and **never ran at all**. The next command (`false`) ran normally.
**Theme?** No.
- **A. Queue in our editor (Warp-style).** While a block is running, ↩ in the input stores the line as "queued" (a small chip above the input), and sends it when the next OSC 133 prompt mark arrives. Raw keys still go to the PTY only when the user is clearly typing into the program (focus moved into the running block, or full-screen apps). Fixes both symptoms; no resource cost.
- **B. Keep the pass-through, but attribute it.** Suppress the tty echo in the old block and take the next block's command text from the bytes we sent. Smaller change, but it can still lose input, as in the second case.
- **C. At least make it visible.** While a command runs, dim the input and show `→ running: keys go to sleep`, so the user knows where keystrokes are going. Cheapest; combine it with A or B.

## 4. Secondary text is below readable contrast, and the theme can't fix it directly
Approximate contrast on the default sunset theme:

| Element | Contrast |
|---|---|
| fold row `··· 1980 lines folded · show all (⌘.)` | **~2.1 : 1** |
| Processes column headers | ~2.5 : 1 |
| Block header metadata (`✓ 0  22ms  ~/Public  19:34:12  2000 lines`) | ~3.1 : 1 |
| Normal row text, for comparison | ~7 : 1 |

WCAG AA asks for 4.5 : 1.
**Theme?** Only partly. All of these use `fg_dim`, which is hard-coded as `mix(foreground, tint, 0.45)` (`tb-config/src/theme.rs:318`). You can only move it by changing the text or tint colours, which also changes everything else. `chrome_text` (80%) affects the rail and header icons, but not these elements.
- **A. Lower the mix to ~0.30.** One constant, default themes reach about 4.5 : 1, nothing else changes.
- **B. Add a `dim_text` theme field** (slider in the drawer next to `chrome` and `ghost`), the same pattern as `chrome_text`. That makes it a genuine user preference.
- **C. Auto-contrast floor.** When the theme is applied, compute `fg_dim` against the effective pane colour (tint × opacity over the background) and push it until it reaches ≥ 4.5 : 1. This also covers the case below. It runs once per theme change, so there's no per-frame cost.
Related: at pane `opacity` 30% on the bright end of the gradient, pane headers and the Memory labels nearly disappeared. That one *is* a user preference (it's a slider), but C would quietly protect against it. Alternatively, the drawer could show a small "low contrast" warning next to the slider.

## 5. A collapsed widget strip leaves a hole in the layout
Seen: I split the terminal pane 4 → git, then git → `demo`. The demo widget collapsed to a header-only strip (`● time 19:36:04`, the 6B rule), but the strip only takes its own ~25 px. The rest of its slot (~75 px under it) stays **empty gradient**. The strip also has no magnify button, so the only way to see the full widget is ⌘M.
**Theme?** No.
- **A. Give the freed height to the sibling.** When a pane renders as a strip, the layout gives it the strip height and the remainder goes to its neighbour, the same as the close rule. Undo that when the space grows back.
- **B. Avoid it at split time.** When a new split would fall below the strip threshold, split the other axis or the parent instead (old 6A).
- **C. Make strips expandable:** add a magnify ⤢ on the strip, and let a click on the strip magnify it. Worth doing whichever of A or B you pick.

## 6. "Show all" on a folded block throws you to the end of the output
Seen: clicking `show all` on the folded `seq 1 2000` block jumped the view to line 1943/2000. You lose the spot you were looking at (line 12 / the fold row).
**Theme?** No.
- **A. Anchor on the fold row.** Keep the row that was above the fold at the same screen y and let the hidden lines expand below it. This is the usual expectation (Warp and GitHub diffs both do it).
- **B. Jump to the first hidden line** (line 13), with that line at the top of the viewport.
- **C. Expand in steps** (`show 100 more` / `show all`), so long outputs never jump far.

## 7. Magnify: the old slot glows brighter than everything else
Seen: while a pane is magnified, its old slot is drawn as a **light grey filled rectangle**. It's noticeably brighter than the dimmed and blurred panes around it, so it pulls the eye away from the modal. The spec (☑️) calls for a dashed outline only.
**Theme?** No.
- **A. Outline only, no fill** (the dashed line at `line` colour), as in FEATURES §2.
- **B. Fill with the same dimmed glass as the other panes**, plus the outline.
- **C. Accent-coloured dashed outline at ~30% alpha,** so it reads as "this is where it goes back".

## 8. Search bar in narrow panes silently drops controls
Seen: in the 325 px pane, ⌘F shows `Aa .* no matches ↑ ↓ ✕`. Scope (`all / commands / output`) and `only matching` are simply gone, with no hint that they exist. The two-row bar (search + FILTER) also takes ~70 px, about 18% of a 400 px pane.
**Theme?** No.
- **A. Overflow `⋯` button** that holds whatever didn't fit (scope, only-matching, and the filter row too when the pane is short).
- **B. Collapse the filter row into a chip** (`filters ▾`, the same as the pane-header chip) until it's clicked or a filter is active. That saves a full row everywhere.
- **C. Icon-only toggles below ~40 cells** (`⊛ ⌘ ⇥` style), with the hint text moved into tooltips.

## 9. No way to change text size from the app
Seen: no ⌘+ / ⌘− / ⌘0 bindings (checked `tb-app/src/actions.rs` defaults), and no size control in the theme drawer. `general.font_size` exists only in `config.toml`.
**Theme?** It's config-tweakable (with hot reload), so it's technically available. But for accessibility, a size you can only change by editing a file counts as a gap; every terminal in your reference set has ⌘+ / ⌘−.
- **A. Add `font_bigger` / `font_smaller` / `font_reset` actions** on ⌘= / ⌘− / ⌘0 (iTerm2 and Wave convention), changing the window's size and writing it back like the drawer does.
- **B. A `font size` slider in the drawer's TEXT section.**
- **C. Per-pane zoom** (Wave-style), stored with the pane. More work, and it's rarely needed.
Cost: each new size re-rasterises the glyph atlas, a one-off spike. Evict the old size so the atlas doesn't accumulate one copy per size.

## 10. Theme drawer: no keyboard use, and no "current preset" indicator
Seen: Tab inside the drawer shows no focus ring and moves nothing, so sliders only respond to the mouse. None of the five presets looks selected, even though the window is on `sunset`. The preset buttons are also grey-on-grey (same contrast problem as #4).
**Theme?** No (preset contrast follows #4).
- **A. Highlight the active preset,** and show a `custom` pill once a slider moves away from it.
- **B. Keyboard navigation:** Tab / ⇧Tab move between controls with an accent focus ring, ←/→ nudge a slider (⇧ for ×10), ↩ picks a preset.
- **C. Move one section at a time with ↑/↓ on the section headers** (which already fold). That's lighter than full B.

## 11. Screen readers see nothing
Seen: the accessibility tree contains only the three traffic-light buttons. To VoiceOver, the panes, blocks, rail and drawer don't exist. This is expected for a wgpu-drawn UI, but nothing in FEATURES or ARCHITECTURE covers it.
**Theme?** No.
- **A. Record it as an open question (❓) in FEATURES** and decide scope. For a personal tool, "not needed" is a valid answer.
- **B. Minimal AccessKit tree:** window → tabs → panes (role, title), with the focused block's command and output as text, and the rail buttons as buttons. AccessKit is lazy: it costs nothing until an assistive app connects, which fits the resource budget.
- **C. Keyboard-complete first:** make sure every rail button, drawer control and widget action is reachable without the mouse (see #10). That helps the most with the least work.

## 12. Smaller things
- **Pane numbers shift when you split.** Opening CPU from pane 1 turned panes 2–7 into 3–8, so ⌃⇧N muscle memory breaks. Wave also numbers by position, so this may be intended. Options: (a) keep it, (b) briefly flash the new numbers after a split, (c) stable numbers that only compact when a pane closes.
- **Two tabs both read `Public`.** `tab_title` should give `Public +6` for the 7-pane tab, but the strip shows `Public`. Possibly a stored `tab.name` from session restore is overriding the summary; worth checking. Options: (a) prefix tab numbers (`1 Public`), (b) disambiguate identical titles with the parent folder, (c) don't restore auto-generated names as user names.
- **Wheel scroll:** one scroll event moved 12 lines in a 2000-line block. I can't judge wheel feel through automation, so please try it by hand.

---

## Not checked
Hover popups and tooltips (background control can't hover), dragging gaps to resize, ⌘⇧F, typing into a tab rename, vim full-screen via a path link, git widget inside a repo, net/clock widgets in a large pane, plugin hot reload, and idle CPU with nothing focused.

## Status (after your choices)
1 C · 2 B · 3 A · 4 B · 5 A+C · 6 A · 7 A (see note) · 8 A · 9 A · 10 B · 11 C · 12a kept. Details: FEATURES §17 item 12. Verified by `cargo test --workspace` (new: tablesort, typing-ahead, shortcuts) and snapshots; not tried by hand: typing-ahead against a real stdin program, drawer keyboard feel, `⋯` row, font-size keys, strips taking the freed height.

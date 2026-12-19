# tblocked — feature spec

*tblocked: a blocky terminal emulator.*

A personal, native terminal emulator written in Rust: block-based like Warp, with Wave-style widgets and panes, and lean on resources.
This file is the **source of truth for what to build** (rules and decisions). **`demos/07-tblocked.html`** is the reference for how it all looks and interacts. Turn on **§** in its rail to see which section each region implements. Where this spec and the demo disagree, the spec wins. (`demos/archive/` holds the earlier topic demos.)

**Status markers**
- ✅ **decided**: the user explicitly chose this.
- ☑️ **accepted**: shown in a demo; the user reviewed it and raised no objection. Treat it as the plan, but confirm if it shapes the architecture.
- 🟡 **proposed**: shown in a demo the user has not reviewed yet, or Claude's interpretation awaiting confirmation.
- ❓ **open**: not decided; ask the user.
- ❌ **rejected / out of scope**.

---

## 1. Principles
- ❌ **No built-in AI**, of any kind.
- ✅ **Hosts the user's real shell (zsh)** through a PTY. Shell integration (OSC 133 prompt/command marks, OSC 7 cwd) finds where each block starts and ends.
- ✅ **Extensible through plugins written by agents.** The plugin API must be easy for an agent to get right (§8).
- ✅ **UX conventions follow Wave Terminal**, then iTerm2 and Warp.
- ✅ **Lean on RAM, CPU and GPU**: a hard requirement (§11). Any feature that would noticeably raise usage gets flagged before it is built.
- ✅ **Native only.** No Electron or webview anywhere, including in plugins.

## 2. Tabs, panes, layout (demos 02, 06)
- ✅ Everything is a pane in a split tree per tab: terminals, built-in widgets and plugin widgets.
- ✅ Panes are resizable by dragging the gaps. ☑️ Double-click a gap to make both sides equal.
- ☑️ Splitting in the same direction as the parent adds a sibling instead of nesting. Closing a pane flattens any nesting left behind.
- ✅ **Closing a pane gives its space back to the pane it was split from**, so split-then-close restores the exact previous sizes. If that pane is gone, the space goes to the neighbour before it, else the one after. The other panes keep their sizes.
- ☑️ Pane header: number (used by ⌃⇧N), icon, title, magnify button, close button.
- ☑️ The **rail** is the slim vertical strip on the right edge of the window (demos 02, 03):
  - Its top part opens a terminal, a built-in widget or a plugin widget as a new pane, split along the focused pane's longer side. Installed widget plugins get their own "plugins" section.
  - ✅ Its bottom part holds the **drawer toggles**: **layouts** (above) and **theme**. Both drawers slide in from the right, work the same way, and only one is open at a time (§14).
- ✅ **Magnify:** the pane animates (~340ms, ease-out) from its slot into a modal above the other panes, which are dimmed and blurred. Toggle it with ⌘⇧↩ (iTerm2) or ⌘M (Wave), or by double-clicking the pane header. Esc or a click outside restores it. ☑️ While magnified, the pane's old slot shows a dashed outline.
- New splits and new tabs start in the focused pane's cwd.
- ✅ **One plugin per pane.** Several panes open at once through **layout templates** (§10).

## 3. Blocks (demos 01, 02, 05)
- ☑️ Each command plus its output forms one block. The header shows the exit status, duration, cwd, start time and line count. Failed blocks get a red left edge.
- ☑️ Block actions: copy output, copy command, re-run, fold, filter lines, plus actions added by plugins (§8).
- ☑️ **Block selection:** ⌘↑ / ⌘↓ jump between visible blocks. With a block selected: ↑↓ move, ↩ re-runs, Space folds, ⌘C copies the block, Esc returns to the input.
- ✅ **Copy a whole block** (issue #24, 2026-12-10): ⌘C on a selected block copies the command and its output together, as plain text: `$ command`, a newline, then the output (a block with no output copies just its `$ command` line; shell-startup output has no command line). Text selected in the input still wins: ⌘C copies that instead. ⌃C is never a copy: it leaves the selection and goes to the shell (clear input or interrupt). The palette has "Copy current block: command and output", "… output" and "… command", which work on the current block (the selected one, else the pinned or last one). Their `[keys]` names are `copy_block`, `copy_output` and `copy_command`, unbound by default. The header buttons are unchanged: "copy" copies the output and "copy cmd" the command.
- ☑️ ⌘K clears all blocks in the pane.
- ✅ **No slash commands:** the input never intercepts typed text; everything typed goes to the shell. ⌘K is the way to clear blocks, and `clear` runs in the shell as normal. (Decided 2026-11-28.)
- ☑️ **Sticky headers:** while you scroll through a long block, its header stays pinned at the top of the pane. It shows the status, duration, cwd, the command and `line N / total`. Clicking it jumps to the start of the block.
- ✅ **Long-output folding**, easy to toggle:
  - **⌘.** folds/unfolds the current block (the selected one, else the one whose header is pinned at the top).
  - **⇧⌘.** turns auto-fold on or off for the pane; the pane header has a matching button.
  - Auto-fold is on by default. Outputs over a threshold (demo: 300 lines ❓ final default) show only the first 12 and last 8 lines, with a "··· N lines folded · show all" row.
  - Search still finds matches in the folded part, shows how many are hidden, and unfolds when you jump to one.
- ✅ **Full-screen apps** (alternate screen: vim, htop, less…) take over the whole pane. When the app exits, its command stays in the history as a block.
- ✅ **Open in editor defaults to vim** (`editor = "vim"`). Clicking a `path:line:col` link runs `vim "+call cursor(line, col)" path` full-screen in the current pane.
- ☑️ Paths (`file:line:col`) and URLs in output are clickable. This comes from the decoration engine (§8.4).

## 4. Search & filtering (demo 05)
- ☑️ **Search in the pane (⌘F):**
  - Searches all blocks, with highlights and a count ("3 / 37 in 3 blocks").
  - ↩ / ⇧↩ or ⌘G / ⇧⌘G move between matches; Esc closes.
  - Toggles: match case ⌥C, regex ⌥R, scope (all / commands / output), and "only matching blocks" ⌥L, which collapses the other blocks into a "··· N blocks hidden" row.
- ☑️ **Block filters** (in the search bar): status (all / failed / ok), slow (> 1s) and directory. They combine with search. Hidden blocks collapse into a clickable "··· N blocks hidden by filter" row.
- ✅ **Filters are remembered per pane** after the search bar closes. A chip in the pane header shows the active filters ("⌕ ✗ failed · 8 hidden"): click it to edit, ✕ to clear. The last search text is kept for the next ⌘F.
- ✅ **Search all panes (⌘⇧F):** an overlay over every pane in every tab.
  - Results are grouped by pane: tab and pane number, title, cwd, match count, and the first few matching lines.
  - Pane titles, cwds and commands count as matches, so it doubles as a "find the right pane" tool.
  - ↑↓ ↩ switches to that pane and jumps to the match.
- ☑️ **Filter lines in one block (⌥⌘F**, or "filter lines" on the block): shows only the matching lines (text or regex), with line numbers and context of ±0, ±2 or ±5 lines; gaps show as "··· N lines".
- ☑️ **Scrollbar markers:** ticks next to the scrollbar for block starts (red for failed blocks) and search matches. Click a tick to jump.

## 5. Input editor (demos 01, 02)
- ☑️ The input is **our own text editor**, pinned to the bottom of the pane. It is not zsh's line editor. On ↩ the command text goes to the shell. (See the HANDOVER risks: what happens to keystrokes while a command is running, and tab completion.)
- ☑️ macOS text editing: ⌥⌫ / ⌥⌦ delete a word · ⌘⌫ / ⌘⌦ delete to line start / end · ⌥← → jump a word · ⌘← → go to line start / end · ⇧ + any movement selects · ⌘Z / ⇧⌘Z undo / redo.
- ☑️ ⇧↩ inserts a newline (multi-line commands) · ↩ runs.
- ☑️ fish-style **ghost suggestion** from history. Accept it with → at the end of the line. 🟡 Tab never takes it (issue #18, see §19).
- ☑️ ↑ / ↓ browse history only when the caret is on the first or last line.
- ☑️ Ctrl+C clears the input, or interrupts the running block (SIGINT).
- ✅ **⌥ while a command runs** (ssh, REPLs): left ⌥ acts as Meta, right ⌥ types special characters (`option_as_meta = "left"`, configurable). At the prompt our editor handles ⌥ itself. (Decided 2026-11-28.)
- ☑️ **Context chips** above the input: cwd and git branch (built in), plus plugin chips (§8.4).
- ✅ The `❯` prompt symbol blinks like a cursor while the input is focused, stays solid while you type, and is dimmed when the input isn't focused. ✅ It **stops blinking after 30 s without input** (stays solid) and resumes on the next key, so idle costs no wakeups. (Decided 2026-11-28.)
- ☑️ Choices made while building Phase 1 (accepted by the user 2026-11-28):
  - ↑ with text already typed browses **only the history entries that start with that text** (like zsh's `up-line-or-beginning-search`); with an empty input it browses everything.
  - Shell-habit keys at the prompt: Ctrl+A / Ctrl+E line start / end, Ctrl+K / Ctrl+U delete to line end / start, Ctrl+W delete word, Ctrl+L clears the blocks (like ⌘K), and left ⌥ + B / F / D as word left / right / delete word.
  - Tab completes locally (🟡 even when a ghost suggestion shows, §19): one match is inserted; several insert their common prefix and open a small menu above the input (Tab / ⇧Tab or ↑↓ move, ↩ picks without running, Esc closes).
  - ↩ on an empty input does nothing (no empty block).
  - An **incomplete command** (open quote, `for` without `done`) is not left hanging in the shell: it comes back into the editor with a notice, so you finish it with ⇧↩ and run it again.
  - ⌘↑ / ⌘↓ stay unbound until block selection lands (§3). *(Bound in Phase 3.)*

## 6. Widgets (demos 02, 03)
- ✅ Widgets are panes.
- ☑️ Built-in widgets: CPU (sparkline + per-core bars), memory, network (down/up), processes, git (follows the last-focused terminal's cwd), clock.
- ✅ Built-in **files** widget (issue #16): a directory listing; double-click a file to open it in vim in a connected terminal pane (§21).
- ✅ **Graphs show values on hover:** a dashed crosshair, a dot on each series, and a tooltip with the time ("12s ago", or an x label the plugin provides) plus each series' value and unit. Bars and per-core columns also show their value on hover. This applies to built-in and plugin graphs alike.

## 7. Themes & config (demos 02, 03)
- ✅ Easy theming with **transparency, glass (backdrop blur) and gradients**.
- ☑️ A theme is about 10 values; every other color (dim text, borders, hover, selection) is derived from them:
  - **Background:** `solid | linear | mesh`, with 3 colors and an angle.
  - **Pane:** tint, opacity, blur, border strength, corner radius.
  - ✅ **Pane borders** (issue #25, 2026-12-10): optional keys in `[theme.pane]` for the borders, unset = today's look. `border_color` (unfocused panes, at `border` strength; default white on dark themes, black on light ones), `active_border_color` (the focused pane; default the accent), `active_border_opacity` (default 0.6), `active_radius` (the focused pane's corner radius, 0–32; default `radius`). Presets leave them unset, so picking a preset resets them. The theme drawer's PANES section has a "borders" row (unfocused · focused colour) and "active" / "act. rad" sliders.
  - **Text:** foreground, accent, secondary accent.
- ✅ **Ghost suggestion text** = the foreground at `suggestion_opacity` (default 0.45).
- ☑️ A live **theme editor** (⌘,) writes `config.toml`. Presets: glass night (default), aurora, sunset, paper, ember.
- ☑️ Config lives at `~/.config/tblocked/config.toml` (TOML, hot-reloaded). A plugin's own config is in its `plugin.toml`.

Example (from demo 02/03):
```toml
[theme]
name = "glass night"
foreground = "#d7dae0"
accent = "#7aa2f7"
accent_secondary = "#bb9af7"
suggestion_opacity = 0.45

[theme.background]
kind = "mesh"            # solid | linear | mesh
colors = ["#0b0d14", "#1e2a4a", "#3b1f4a"]
angle = 135

[theme.pane]
tint = "#141824"
opacity = 0.55
blur = 18
border = 0.10
radius = 10
# optional, unset = the defaults below
# border_color = "#ffffff"          # unfocused panes (white on dark themes, black on light)
# active_border_color = "#7aa2f7"   # focused pane (the accent)
# active_border_opacity = 0.6
# active_radius = 10                # focused pane's corner radius (`radius`)
```

## 8. Plugins (demos 03, 04)
✅ **Plugins are separate processes** that exchange **newline-delimited JSON over stdin/stdout** (stderr is for logs), each described by a `plugin.toml` manifest. The reasons:
- Agents can write them in any language (Python, TypeScript, bash + jq).
- They can be tested by running them.
- There is no SDK or ABI to build against.
- A crashing plugin cannot take tblocked down.

Alternatives considered and rejected for now:
- WASM components: typed and sandboxed, but the toolchain is fiddly for agents.
- Embedded Lua: simple, but less isolated and has no rich UI of its own.

### 8.1 Kinds
- ☑️ `widget`: lives in a pane, and is long-running while visible.
- ☑️ `block-action`: adds a button to matching blocks (`when = "output_is_json" | "exit_nonzero" | "always"`). It runs once per click and renders its result under the block (example: `json-table` → "as table").

### 8.2 Protocol (version 1)
- ☑️ Handshake: the host sends `init {protocol, pane{cols,rows}, theme{dark}, config}`; the plugin replies `hello {protocol}`.
- ☑️ Plugin → host: `render {view, target?: "pane"|"block"}`, `notify {text}`, `run {command}`, `open_url {url}`, `log {level,msg}`.
- ☑️ Host → plugin: `event {event:"click", target, data}`, `context {cwd, git{branch}}`, `invoke {action, block{command, output, exit}}`, `resize {pane}`.
- ☑️ **View nodes**, drawn natively by the host in the current theme:
  - layout and text: `col`, `row` `{children, gap?}`; `text {value, tone?, size?}`; `stat {label, value, unit?, tone?}`
  - data: `bar {value, max, label?, tone?}`; `sparkline {series[{name, values, tone?}], unit?, step?, x?, max?}` (hover per §6)
  - collections: `table {columns, rows[[cell]], actions?[{id,label}]}`, where a cell is a string or `{text, tone}`; `list {items[{id?, title, subtitle?, badge?}]}`
  - misc: `badge`, `button {id, label}`, `divider`
- ☑️ **Tones only, never raw colors:** `dim accent accent2 ok warn err`. Every plugin matches every theme.

### 8.3 Manifest, permissions, lifecycle
- ☑️ `plugin.toml` holds name, version, kind, title, icon, description, `command = [...]`, `protocol = 1` and `restart = "never"|"on-failure"|"always"`, plus `[permissions]`, `[block_action]`, `[config]` and contribution sections (§8.4).
- ☑️ **Permissions** (anything not declared is denied, and the denial is logged with the exact fix):
  - ✅ **Enforcement level (v1):** `context`, `terminal` and `open_url` are enforced by the host (they go through our protocol). `exec` and `net` are **declared and audited**: `tb plugin check` watches child processes and connections during the soak test and fails on anything undeclared. The docs say plainly that this is not a sandbox. (Decided 2026-11-27.)
  - `exec = [binaries]`, `net = [hosts]`
  - `context = bool` (receives the cwd/git of the active terminal)
  - `terminal = ["run"]` (may run commands in a pane)
  - `open_url = bool`
- ☑️ **Crash isolation:** a crashed plugin pane shows the exit code, how long it ran and the last stderr lines, with buttons to restart or open it in the manager.
- ✅ **Hot reload:** when a plugin's files change, the host restarts it (debounced) in place.
- ✅ **Lifecycle for resources** (§11): widget processes start only while their pane is visible, pause in hidden tabs, and stop after an idle timeout.

### 8.4 Other places plugins hook in (demo 04)
- ✅ **Palette entries**, listed in the manifest. The process starts only when the entry is used; the palette can ask for an argument whose choices come from the plugin.
- ✅ **Context chips**: a short command run on `cd` / prompt, with the result cached (e.g. kube context, venv, AWS profile).
- ✅ **Block decorations**: regex rules in the manifest that tblocked runs itself (no plugin process). They make links (`action = "open"` → vim) and add counts to the block header (`1 error`).
- ❌ Prompt replacement: the input editor owns the input line, and chips cover the use case.
- ⏸ Status-bar segments: later.

### 8.5 Tooling (demo 03)
- ☑️ **Plugin manager pane:** a list of plugins with status dots, and per-plugin tabs for Overview (processes, message counts, restarts, permissions, enable/disable, open as pane, run check), `plugin.toml`, Source, and Protocol (a live stdin/stdout/stderr log).
- ☑️ **CLI for agents:**
  - `tb plugin new <name> --lang python|ts|bash` scaffolds `plugin.toml`, a working main file, `AGENTS.md` and `schema.json`.
  - `tb plugin check <name>` checks the manifest, command, handshake, view schema and permissions, then runs a 15s soak test. Errors give exact JSON paths and fix hints; `--json` gives machine-readable output.
  - Also: `tb plugin list | schema | logs <name>`.

## 9. Command palette (demos 04, 06)
- ✅ The palette exists and plugins can add entries.
- 🟡 Opened with ⌘⇧P (demo: ⌥P or the title-bar button). Each entry shows its shortcut.
- 🟡 **Ranked fuzzy matching** on the entry label: exact substring first, then letters at word starts, then consecutive letters (e.g. `ldel` → "Layout: delete…"). With an empty query, entries are grouped by source (tblocked / layouts / each plugin). With a query, results are one ranked list, each tagged with its source.
- 🟡 **Two-step entries** (label ends in "…"): picking one opens a second list of choices, e.g. "Layout: delete…" → which layout, "Docker: restart container…" → which container (choices supplied by the plugin). ⌫ on an empty filter or Esc goes back a step.

## 10. Layout templates (demo 07; first shown in archived demo 06)
- ✅ Layout templates open several panes at once.
- 🟡 Defined in `config.toml` under `[layouts.<name>]` as a split tree with `split = "row"|"col"`, `sizes = [...]` and `panes`. Leaves are `type = "terminal"` (optional `title`, `run`, `cwd`), `type = "widget"` (`widget = ...`) or `type = "plugin"` (`plugin = ...`).
- 🟡 `cwd = "inherit"` (from the pane you open it from) or a path; a pane can override it.
- 🟡 `open_in = "new-tab" | "replace-tab"`; optional `key` (e.g. ⌘⌥1).
- 🟡 Opened from the palette ("Layout: open dev"), the tab "＋ ▾" menu, the per-layout hotkey, or the **layouts drawer**.
- ✅ **The layouts panel is a drawer**, toggled from the rail just above the theme toggle, and it behaves like the theme drawer (glass, slides in, ✕ / Esc closes). It holds layout cards with thumbnails, open in a new tab / replace tab, delete, save tab as layout, the startup layout and the TOML preview. (Built as a drawer in demo 07.)
- ✅ **Menus and drawers are closable:** the "＋ ▾" menu closes with Esc, its ✕, the ＋ button again, or a click outside. Drawers close with ✕, Esc or their rail toggle; also "Layouts: show/hide panel" in the palette.
- ✅ **Layouts can be deleted** from the "＋ ▾" menu (✕ on hover, menu stays open), from the layouts panel (✕ on a card), and from the palette ("Layout: delete…").
- 🟡 Deleting doesn't ask for confirmation. Instead a toast offers **undo**, which restores the layout in its original position; the palette also gets a "Layout: undo delete (name)" entry. Deleting the startup layout resets startup to a single terminal. Tabs already opened from that layout keep their panes.
- 🟡 **Save current tab as layout**: captures the split tree, current sizes, pane types, titles and run commands, and writes TOML.
- 🟡 Startup layout: `startup_layout = "<name>"` in `[general]`.
- ✅ **At launch, the restored session wins** (§13.4). `startup_layout` is used only when there is no saved session or `restore_session = false`. (Decided 2026-11-28.)
- Cost: one shell per terminal pane, plus whatever `run` starts. Widgets and plugins follow the visible-only lifecycle.

## 11. Resource budget (hard requirement)
✅ The app must use a minimal-to-reasonable amount of RAM, CPU and GPU. Flag anything that would noticeably raise usage before building it.

Principles:
- **Render only when something changes.** No continuous redraw loop; idle ≈ 0% CPU/GPU. Animations render only while they run. The cursor blink costs at most one tiny redraw per half-second.
- **Native only.** No Electron or webview (the biggest single saving vs Wave). Plugin UI is the declarative view nodes.
- **Pay only for what's visible.** Widgets and plugins in hidden tabs pause; polling stops when nothing shows the result.
- **Bounded memory.** Scrollback per pane is capped (lines/MB; ❓ defaults). Old blocks can be compressed or spilled to disk. Ring buffers (plugin logs) are capped.
- **Lay out only visible lines.** Huge outputs cost no more to draw than small ones.
- **Background work stays off the UI thread** (search, search-all-panes) and nothing keeps running afterwards.

| feature | cost | mitigation |
|---|---|---|
| GPU text rendering | baseline | glyph atlas + one surface; redraw on change only |
| blocks + editor | low | store output once; lay out visible lines only |
| scrollback | ⚠ grows | per-pane cap; compress / spill old blocks |
| mesh / gradient background | low | static texture, rebuilt on resize. **Animated backgrounds: not planned** (constant GPU) |
| glass pane blur | low–med | blur the cached background once per resize; the blur behind magnify is live only during the animation, then snapshotted |
| OS transparency / vibrancy | low | done by the compositor |
| magnify animation | low | ~20 frames then idle |
| hover tooltips | ~none | redraw one pane on mouse move |
| built-in widgets | low | 1–2s refresh, only while visible |
| processes widget | ⚠ med CPU | ≥2s refresh, only while visible |
| plugin widget processes | ⚠ **5–40 MB each** (bash ≈ few MB, Python ≈ 10–20 MB, Bun/Node ≈ 30–50 MB) | visible-only lifecycle; show RSS in the manager; `plugin check` warns above a budget |
| block actions | while running | one-shot |
| palette / chips / decorations | ~none / low | listed in the manifest; chips cached; decorations are our regexes |
| search / search all panes | burst | background thread over capped scrollback; incremental results |
| hot reload (config + plugins) | low | one file watcher |
| status-bar segments | ⚠ like widgets | deferred |

## 12. Keybindings (consolidated)
The demos run in a browser, which reserves some ⌘ keys, so some demos use ⌥ instead. **The real bindings are the ones listed here.** Keybindings are configurable in `config.toml` under `[keys]` (✅ §15.2).

| area | key | action |
|---|---|---|
| tabs | ⌘T · ⌘W | new tab · close pane (closing the last pane closes the tab) |
| tabs | ⌘[ / ⌘] · ⌘1…9 | previous / next tab · go to tab N |
| panes | ⌘D / ⌘⇧D | split right / down |
| panes | ⌘N | new terminal pane |
| panes | ⌃⇧ ← → ↑ ↓ · ⌃⇧1…9 | focus the pane in that direction · focus pane N |
| panes | ⌘⇧↩ · ⌘M | magnify / restore |
| app | ⌘⇧P · ⌘, | command palette · theme/settings |
| widgets | ⌘⌥E 🟡 | files widget (§21; the other rail widgets are ⌘⌥C M N P G O, §17.12) |
| palette | ↑↓ · ↩ · ⌫ (empty) / Esc | move · run or open the next step · back a step / close |
| layouts | user-defined (e.g. ⌘⌥1) | open that layout |
| blocks | ⌘↑ / ⌘↓ | select previous / next block |
| blocks | ↑↓ · ↩ · Space · ⌘C · Esc | (block selected) move · re-run · fold · copy command and output (✅ issue #24) · back to input |
| blocks | ⌘K | clear blocks |
| blocks | ⌘. · ⇧⌘. | fold/unfold current block · auto-fold on/off for the pane |
| search | ⌘F · ⌘G / ⇧⌘G | search pane · next / previous match |
| search | ⌥C · ⌥R · ⌥L | (in search) case · regex · only matching blocks |
| search | ⌘⇧F · ⌥⌘F | search all panes · filter lines in the current block |
| editor | ⌥⌫ ⌥⌦ · ⌘⌫ ⌘⌦ | delete word · delete to line start/end |
| editor | ⌥← → · ⌘← → (+⇧) | jump a word · line start/end (select) |
| editor | ⇧↩ · ↩ | newline · run |
| editor | → (at end) | accept ghost suggestion (not Tab) |
| editor | ↑ / ↓ · Ctrl+C · ⌘Z / ⇧⌘Z | history · clear input or interrupt · undo / redo |

Note: ⌘M normally minimizes on macOS; we override it, as Wave does.

**Keys sent to running programs.** ⇧↩ sends `ESC CR`, the same as left-⌥↩, so a program like Claude Code can tell it apart from ↩ and insert a newline instead of submitting. Wave also gives ⇧↩ its own sequence. (Added 2026-11-29.)
- 🟡 **Kitty keyboard protocol:** let programs push, pop and query it (`CSI > flags u`, `CSI < u`, `CSI ? u`); while it is on, encode ambiguous keys as `CSI codepoint;mods u`, e.g. ⇧↩ as `CSI 13;2u`, and keep ⌃I separate from Tab. This is the standard fix that Claude Code, neovim and helix use when a terminal supports it. Runtime cost is negligible: one small mode stack per pane.

## 13. Open questions (ask the user)
1. ✅ **Platforms:** macOS only for v1, with a portable core: OS-specific code (vibrancy, PTY details, process info, key names) sits behind a thin platform seam so Linux stays cheap to add later. (Decided 2026-11-27.)
2. ✅ **v1 scope:** the five phases in ARCHITECTURE.md §16 (0 skeleton · 1 core · 2 layout and look · 3 block power features · 4 extensibility); v1 = the end of Phase 4. (Decided 2026-11-28.)
3. ✅ **Tab completion: hybrid.** Paths, commands and history are completed in-process, instantly. Argument completion (git, kubectl, ssh hosts…) asks the pane's own idle zsh through a hidden widget from our shell integration; no extra process. The zsh part may land after Phase 1. (Decided 2026-11-27; mechanism in ARCHITECTURE.md.)
4. ✅ **Session restore: layout + cwds.** Tabs, split tree, sizes, pane types, titles and each terminal's cwd come back with fresh shells (same serializer as layout templates). Scrollback is not restored. (Decided 2026-11-27.)
5. ✅ **Default limits, all in `config.toml` and hot-reloaded:** scrollback cap 16 MB of output per pane and 64 MB in total; fold threshold 300 lines (show first 12 / last 8). (Decided 2026-11-28; values tunable without rebuilding.)
6. ✅ **Rail:** always visible by default, hideable with `rail = false` (§15.1). (Decided 2026-11-28.)
7. ✅ **Configurable keybindings:** yes, under `[keys]` (§15.2). (Decided 2026-11-28.)
8. ✅ **Name and command:** the project keeps the name **tblocked** (the "t" is for *terminal*: a terminal in blocks; secondary readings: tiled, translucent). The **command is `tb`** (`tb plugin new|check|list|schema|logs`, `tb --action …`); `tblocked` stays the app, bundle, config directory and `TBLOCKED_PLUGINS_DIR` name. Tagline: *"tblocked: a blocky terminal"*. Availability checked 2026-11-28: `tblocked` is free on crates.io and Homebrew and unused on GitHub; `tb` is taken as a crate name and by two small unrelated GitHub tools, which only matters if we publish or distribute (then ship the `tb` binary from a differently named crate). Alternatives considered and dropped: cairn, cblock, cobble, blok, pith. Not yet checked: trademarks, domains. (Decided 2026-11-28.) *Status:* done: the cargo binary is `tb`, `scripts/bundle.sh` links it as the bundle executable, and the docs' command examples say `tb`.

## 14. Interaction model (how features combine)
These rules decide how features combine. They drive the focus and input-routing design. (The demos implement them only partly; follow this section.)

### 14.1 Esc
- ✅ **Esc closes only the topmost active layer, one layer per press.** Nothing underneath reacts to the same keypress (demo 06 fixed this).
- 🟡 Order, topmost first:
  1. palette: a second step goes back one step first
  2. search-all-panes overlay
  3. menus (＋ ▾)
  4. the open drawer (theme / layouts)
  5. in the focused pane: line-filter strip → search bar
  6. block selection
  7. magnified pane
- ✅ **While a full-screen app (vim, less…) runs in the focused pane, Esc goes to the app.** The exception is an app-level layer open above it (palette, overlay, menu, drawer): that layer takes Esc first. Restore a magnified pane with ⌘⇧↩ / ⌘M instead.
- ✅ **⌘F over a full-screen app** opens the search bar and **highlights matches on the app's visible screen** but never moves the app's cursor or scrolls it (it searches only what is on screen). While the search bar is open it takes Esc first; after it closes, Esc goes to the app again. (Decided 2026-11-28.)

### 14.2 One overlay at a time
- ✅ The palette, search-all-panes overlay, ＋ ▾ menu, theme drawer and layouts drawer are **mutually exclusive**: opening one closes whichever is open.
- 🟡 **Magnify is a pane state, not an overlay.** A magnified pane stays magnified while the palette or a drawer opens above it (e.g. to run a palette command on it). This is an interpretation; confirm with the user.

### 14.3 Search scope
- ✅ **⌘F searches the focused pane, whatever its type:**
  - terminal pane: blocks (§4);
  - plugin manager: the active tab's content (`plugin.toml`, source, protocol log);
  - plugin or widget pane: the visible text of its view.
- ✅ **⌘⇧F (all panes) works as in §4 but covers terminal panes only:** blocks, plus pane titles, cwds and commands. 🟡 Plugin and widget panes are left out, to keep results focused (the user's lean: "might feel overwhelming").

### 14.4 Highlight precedence on a line
- ✅ As in demo 05: **search highlights win.** While a search is active, links and plugin decorations on lines with matches are not drawn; they come back when the search closes. Lines without matches keep their links and decorations.

### 14.5 Pane header and pane top
- ☑️ **Pane header** (as in demo 05), left to right:
  - number · icon · title (+ cwd)
  - [remembered-filter chip, only while filters are on]
  - auto-fold toggle · search · search all panes · magnify · close
  - 🟡 Plugin panes add a status dot (running / crashed).
  - 🟡 At narrow widths, the secondary buttons fold into a "⋯" menu, and the chip and title truncate.
- ✅ **Top of the pane** (as in demo 05), from the header down:
  1. the search bar (while open)
  2. the sticky header of the block being scrolled
  3. the line-filter strip, inside its own block just below that block's header

  Nothing else claims the top of a pane. The plugin manager's tab row is part of its own body. A full-screen app covers the whole pane body, and the header stays.

## 15. Choices made while building Phase 2
Built on branch `phase-2` (2026-11-28). These were Claude's calls where the spec or demo left room; the user accepted all of them on 2026-11-28.
1. ✅ **Rail (§13 Q6):** always visible by default, hideable with `rail = false` in `[general]`. It shows only what works today: a terminal button on top, the theme toggle at the bottom. Widgets, plugins and the layouts drawer join in Phase 4.
2. ✅ **Configurable keys (§13 Q7):** `[keys]` maps a key to an action name, e.g. `"cmd+shift+t" = "new_tab"`; `"none"` unbinds. Names: `new_tab close_pane prev_tab next_tab tab_1…tab_9 split_right split_down new_pane focus_left/right/up/down focus_pane_1…9 magnify theme_drawer clear_blocks quit`. Bad entries show a warning toast and are skipped.
3. ✅ **⌘9** goes to the last tab (as in browsers and Wave); ⌘1–8 go to that tab.
4. ✅ Closing the **last pane of the last tab quits** (⌘W, its ✕, or `exit` in the shell).
5. ✅ **Clicking an unfocused pane only focuses it**; the click isn't passed to a program running there. The wheel scrolls the pane under the pointer, focused or not.
6. ✅ **While magnified:** ⌃⇧ arrows / ⌃⇧N do nothing; splitting restores the pane first. ⌘⇧↩ / ⌘M / Esc / a click on the dimmed area restore it. Pressing magnify again mid-animation reverses it smoothly.
7. ✅ **Theme drawer colours:** click a swatch, then type a hex value (applies live once it has 6 digits; ↩ / Esc / Tab or a click elsewhere ends it). No colour-picker popup. Picking a preset keeps your ghost opacity.
8. ✅ **Saving the theme:** 0.4 s after the last change, only the `[theme]` section of `config.toml` is rewritten; your comments, order and other sections are kept. ✅ **Presets are never overridden:** editing a preset makes a new theme named `untitled`; a name you gave the theme yourself is kept.
9. ✅ **Config errors:** a toast at the top of the workspace (location + reason) and the previous config stays in effect; with a broken file at launch, defaults are used. Unknown keys get a warning toast. Toasts disappear after 6 s.
10. ✅ **Glass:** panes are tinted over the window background but not blurred (blurring a smooth gradient changes nothing visible). Real blur is used where something detailed sits behind glass: the theme drawer and the magnify backdrop. The theme's `blur` value sets the drawer's blur.
11. ✅ **Tab titles (v1):** the focused pane's title (set by the program) or its directory name; ~ for home. Pane headers show the number, `›_`, the title (default `zsh`) and the cwd. ⏸ Later: naming tabs yourself.
12. ✅ **Session file:** `~/Library/Application Support/tblocked/session.toml`, written on quit and 2 s after a layout or cwd change. `--no-session` skips it.
13. ✅ **Window opacity** (asked for after Phase 2; confirmed 2026-11-28): `opacity` in `[theme.background]` (0–1, default 1), the "window" slider in the theme drawer. Below 1 the desktop and other apps show through the pane area only: the background between panes, and the panes in proportion to their tint (a pane at 55% tint over a 50% window ends up about 78% opaque). The title bar and rail stay opaque. Text stays fully opaque. Presets don't change it. What's behind the window is not blurred (that would need the macOS window-server blur); the drawer and magnify backdrop still blur what's inside the window.

## 16. Choices made while building Phase 3
Built on branch `phase-3` (2026-11-28): sticky headers, folding and auto-fold, block selection and block buttons, search with filters and the header chip, search all panes, line filters, scrollbar markers, links that open vim, zsh argument completion, and the scrollback cap over all panes. New `[keys]` action names (§15.2): `search search_all find_next find_prev fold_block auto_fold filter_lines select_prev_block select_next_block`. These were Claude's calls where the spec or demo left room; the user accepted all of them on 2026-11-28.
1. ✅ **Which match first:** typing a search jumps to the **newest** match (the bottom of the pane), and ↩ / ⌘G go on from there (wrapping). The demo jumps to the oldest.
2. ✅ **⌘G with the bar closed** opens it with the last query instead of moving.
3. ✅ **Directory filter:** a button that cycles through the directories of the pane's blocks (`dir: any ▸` → each cwd → any), not a dropdown.
4. ✅ **Narrow panes:** below about 380 pt wide, the header drops `fold:auto`, ⌕ and ⌕⌕ (their keys still work) instead of folding them into a "⋯" menu.
5. ✅ **Block buttons** (filter lines · fold · copy · copy cmd · re-run) show on the hovered block, the selected block and the pinned header. "copy cmd" is new; "copy" copies the output.
6. ✅ **Clicking a block header selects the block**; double-clicking it folds (hides) its output. Clicking the pinned header jumps to the block's start and selects it.
7. ✅ **With a block selected, any other key** (a letter, Tab…) goes back to the input and is typed there.
8. ✅ **Line filter:** the query is a regex (plain text works too) and ignores case. It works on finished blocks only ("wait for the command to finish" otherwise). Esc closes the strip even when the input has the keys, because it is the topmost layer (§14.1).
9. ✅ **Links:** `http(s)://…` opens in the default browser. `path:line[:col]` needs a line number; the path is resolved against the block's directory, and a missing file shows a toast. It opens in the pane only while the shell is at the prompt (otherwise a "busy" toast), with `editor` from config: vim gets `"+call cursor(l, c)"`, other editors `+line`. Re-run follows the same "only at the prompt" rule.
10. ✅ **Search all panes:** each pane lists its first 4 matching lines plus "N more"; choosing a line opens that pane's search on it and **clears that pane's block filters** so the match is visible.
11. ✅ **⌘F over a full-screen app** shows "N on screen" as its count.
12. ✅ **Clicking the marker strip** scrolls to that point of the list (ticks mark block starts, failed blocks in red, and matches).
13. ✅ **zsh completion:** Tab in an argument position shows local results at once and asks zsh in parallel; zsh's candidates merge in if nothing was typed since. The answer may take up to **1 s** (ARCHITECTURE §8 said 300 ms; the first Tab for a command like `git` makes zsh load its completion function). Descriptions from zsh (`commit -- record changes`) show in the menu.
14. ✅ **Scrollback cap over all panes (64 MB):** when the total is over, the oldest finished block in any pane is dropped first.
15. ✅ **Not in this phase:** decoration counts in block headers ("1 error") come with plugin manifests (Phase 4); ⌘F in plugin and widget panes comes with those panes (Phase 4); mouse text selection in blocks is not in the spec yet.


## 17. Choices made while building Phase 4 (in progress, branch `phase-4`)
All items ☑️ accepted 2026-11-28 (items 1–3 and 5–10 in the first round; 4 and 11–21 in the second: item 4 as built, since it works well for you).
1. ☑️ **Rail:** one button per built-in widget (cpu, mem, net, procs, git, clock), then one per installed widget plugin, then the theme toggle at the bottom. Buttons that don't fit are cut off (the palette will list everything). A new pane splits along the focused pane's longer side, like a terminal.
2. ☑️ **Visible-only costs:** a built-in kind is sampled once per interval however many panes show it, and only while a pane of that kind is in the active tab (cpu, memory, network, clock 1 s; processes 2 s; git 3 s). Measured: 5 widgets visible ≈ 1.7% CPU, in a hidden tab ≈ the cursor blink only (ARCHITECTURE §15.7).
3. ☑️ **Git widget** follows the cwd of the terminal focused last (clicking a widget doesn't change that). It runs `git status` on a short-lived thread, never on the UI thread.
4. ☑️ **Widget panes:** wheel / ↑↓ / PgUp / PgDn scroll; Esc restores a magnified widget; the header has only magnify and close. search-all and block actions skip them. ⌘F works in them (item 21).
5. ☑️ **Plugin panes:** header shows a status dot (green running, red crashed, grey otherwise). A crashed plugin shows "this plugin stopped", the exit code, how long it ran, the last stderr lines and a **restart** button; `restart = "on-failure"` or `"always"` also restarts after 1, 2, 4 … 30 s. No hello within 5 s counts as a crash.
6. ☑️ **Hidden plugin panes** are paused (SIGSTOP) and stopped after 5 minutes; they start again when shown.
7. ☑️ **Plugin hot reload:** a kqueue watcher on `~/.config/tblocked/plugins` (the folder, each plugin folder and the files in them, one level). 300 ms after the last change, only the plugins whose folder changed restart in place. Measured idle cost: no wakeups (one thread blocked in `kevent`).
8. ☑️ **`open_url`** from a plugin opens only `http`, `https` and `mailto` (anything else shows a toast), and only with `permissions.open_url = true`.
9. ☑️ **Plugin pane size** is sent as the pane body in terminal cells (`init.pane` and `resize`), so plugins can lay out text the way terminal programs do.
10. ☑️ **Panes without a terminal:** a tab (or the whole window) can hold only widgets. Closing the last shell leaves them running; the git widget then follows the home directory. `widget_tab_cpu` (and the other kinds) opens a new tab with just that widget, and a widget-only session restores without starting a shell. Closing the last pane of any kind still quits.
11. ☑️ **Review fixes (REVIEW-phase-4.md, your choices 1–7):**
    - *Tables:* numbers keep their width, the name column gives way first (down to 6 cells); memory is compact (`263M`); cpu shows `–` until the second sample.
    - *Sparklines:* every sample has the width of a 120-sample ring, so a young series fills from the right and the left stays empty.
    - *Chrome contrast:* new theme field `chrome_text` (0.3–1, default 0.8) for rail labels and pane-header buttons; a "chrome" slider in the drawer.
    - *Theme drawer:* sections fold (click a header); new theme field `drawer_opacity` (0.4–1, default 0.72, "drawer" slider under Panes) so the panes show through. The drawer was already 320 pt wide, so I did not narrow it.
    - *Tab titles:* `zsh ~ +2` (the focused terminal's title, else the first terminal's, then the number of other panes). Double-click a tab, or the `rename_tab` action, renames it: Enter keeps, Esc drops, an empty name goes back to automatic. Names persist in the session.
    - *Short widget panes* (under ~6 text rows) collapse to a header strip showing a one-line summary (`CPU 24%`); only ✕ stays, double-click the header to magnify. The slot below the strip stays empty.
    - *Rail:* a divider between built-ins and plugins; plugins show their `icon` (a glyph, or a name like `puzzle` → ✦; see `ICONS` in `tb-plugin/src/manifest.rs`), also in the pane header.
12. ☑️ **Hands-on review fixes (REVIEW-ui-handson.md, your choices):**
    - *Tables (1, 2):* click a header, or press `s`, to sort (again reverses; ▾/▴ marks it). Works for plugin tables too. Rows are re-ranked at most every 3 s, values update every tick. Processes shows a `pid` column when there is room and lists up to 60 by cpu plus 60 by memory; the pane scrolls through them. The sort is not saved with the session.
    - *Typing ahead (3):* while a command runs, keys edit the next command (shown at the input line with a hint); ↩ queues it and it is sent at the next prompt, as a block with its own command text. ⌃C ⌃D ⌃Z ⌃\ still reach the program. Click the running command's output to type into the program instead (until it ends).
    - *Dim text (4):* theme field `dim_text` (0.3–1, default 0.7, was a fixed 0.55) with a "dim text" slider.
    - *Strips (5):* a collapsed widget keeps only its header height and its stacked neighbours get the freed height; a strip has ⤢, and clicking it magnifies.
    - *"show all" (6):* the fold row stays where it was; the hidden lines open below it.
    - *Magnify (7):* the empty slot is filled with the same glass as the other panes (it was bare wallpaper, which is what glowed); the dashed outline stays.
    - *Search bar (8):* options that don't fit sit behind `⋯`, which opens a row for them.
    - *Text size (9):* ⌘= / ⌘⇧= bigger, ⌘− smaller, ⌘0 reset (13 pt); 1 pt steps, saved to `general.font_size`.
    - *Drawer keys (10):* Tab / ⇧Tab move a ring between controls, ←/→ nudge a slider (⇧ ×10), ↩ / Space press the focused control (fold a section, pick a preset, type a colour).
    - *Keyboard (11):* default keys for the rail: ⌘⌥C cpu, M memory, N network, P processes, G git, O clock; ⌘⌥R renames the tab. Not yet reachable by keyboard: buttons inside a plugin's view.
    - *Pane numbers (12a):* unchanged, they follow position.
13. ☑️ **Keys list and text-size badge:** a `keys` button above `theme` in the rail (also ⌘/, action `keys`) opens a modal listing the keybindings in force (defaults plus your `[keys]` overrides; fixed keys like Esc and the editor keys are listed as text). Esc or a click outside closes it. Changing the text size shows a short toast, `text size 15 pt · 115%`, replaced on each press (100% = 13 pt).
14. ☑️ **Command palette (first slice):** ⌘⇧P (action `palette`) opens a centered panel with a filter field. Empty filter: entries grouped (tabs & panes, blocks & search, look, help), each with its shortcut as currently bound. With a filter: one ranked list (substring, then word starts, then consecutive, then scattered letters). Entries ending in "…" open a second step (Go to tab, Focus pane, Open widget — built-ins and installed plugins, Theme preset); Esc or ⌫ on an empty filter goes back a step, then closes. ↑↓ or hover select, ↩ or click runs, a click outside closes. Terminal-only commands (fold, filter lines, clear blocks) appear only when a terminal is focused. It also lists every widget the rail has no room for. **Not in this slice:** plugin-supplied entries (`[palette]` in `plugin.toml`), layout commands (they come with layouts), a rail or title-bar button.
15. ☑️ **Plugin palette entries:** `[[palette]]` entries (`id`, `label`) in any plugin's `plugin.toml` appear in the palette, in a group named after the plugin (and tagged with the plugin name when you filter). The plugin's process starts only when an entry is used: `init` → `hello` → `invoke {action: <id>}`, then it is stopped after 10 s (or when it exits). A label ending in "…" opens a second step: the host sends `invoke` without `arg`, the plugin answers with a new message `{"type":"choices","items":[{label, value?, hint?}]}`, and the pick goes back as `invoke {action, arg}` on the same process (kept up to 30 s while choosing; Esc / ⌫ stops it). Effects use the usual rules: `notify` toasts, `run` goes to the terminal focused last and needs `permissions.terminal = ["run"]`, `open_url` needs `permissions.open_url`. New `kind = "command"` for a plugin with no pane (it is not on the rail). `tb plugin check` invokes every entry on a fresh process and fails if a "…" entry gives no `choices` within 3 s. Protocol v1 gained `choices` (additive).
16. ☑️ **Plugin manager pane:** the `manage` button in the rail (also the palette's "Plugin manager" and the action `plugin_manager`, which has no default key) opens it as a pane, or focuses one already open in the tab. On the left: every plugin folder with a status dot (green running, red crashed or invalid, grey otherwise), kind and status; in a narrow pane the list becomes a row of chips. On the right, four tabs for the selected plugin: **overview** (kind, command, restart policy, palette entries, one line per running process with its memory, uptime and message counts, restarts, the five permissions, and buttons: disable/enable, open as pane, restart, run check), **plugin.toml**, **source** (the first file in the command that sits in the plugin's folder, 400 lines max), and **protocol** (the live stdin/stdout log and the stderr tail; it follows the end until you scroll up). `run check` runs `tb plugin check` with a 3 s soak on a thread and shows the result in the overview. An invalid `plugin.toml` shows its problems with fixes. **Disable** writes a `.disabled` file in the plugin's folder (the plugin leaves the rail and palette, its panes stop and say so); enable removes it. The crash view of a plugin pane gained an "open in manager" button. It refreshes once a second while visible and costs nothing otherwise; the session remembers that it was open. ⌘F inside it comes with the widget-search slice.
17. ☑️ **Layouts (first full slice):** `[layouts.<name>]` in `config.toml` is a split tree (`split`, `sizes`, `panes`; leaves `type = "terminal"|"widget"|"plugin"|"manager"` with `title`, `run`, `cwd`, `widget`, `plugin`) plus `desc`, `cwd` (`inherit` = the terminal you open it from, or a path), `open_in = "new-tab"|"replace-tab"` and `key` (e.g. `cmd+alt+1`). Broken layouts are left out and reported in a toast. A pane's `title` is pinned (programs can't change it); `run` is typed into the shell once it is ready; replacing a tab closes its old panes and shells.
    - **Open:** the layout's own hotkey, palette (`Layout: open dev`, `Layout: open in this tab…`), the `＋ ▾` menu beside `＋` (✕ on a row deletes it, the menu stays open; Esc, a click outside or ▾ again closes), or the **layouts drawer** (rail button `layout`, palette "Layouts: show/hide drawer"; cards with a thumbnail, hotkey and ★ for the startup layout; the selected card has open in new tab / replace this tab / ★ / ✕ and its TOML; ↑↓ pick, ↩ opens).
    - **Save:** "save this tab as a layout…" (drawer button, `＋ ▾` menu, or palette "Layout: save current tab as layout…", which asks for a name; an existing name is replaced). It writes the split tree, sizes, pane types and pinned titles into config.toml; the rest of the file and its comments are untouched. It does not capture `run` commands (the shell's history isn't a reliable source).
    - **Delete / undo / startup:** deleting asks nothing and gives a toast; the palette gets "Layout: undo delete (name)". `general.startup_layout` (★ in the drawer, palette "Layout: set startup layout…") is used only when there is no saved session or `restore_session = false`; deleting the startup layout resets it.
    - **Not yet:** the `key` hotkey list in the keys modal, layout hotkeys shown in the ＋ ▾ menu beyond the chord text, drag-reordering.
18. ☑️ **Plugin context chips:** `[[chip]]` entries (`label`, `command`) in any plugin's `plugin.toml` (typically `kind = "command"`, no process) show as chips after the cwd and git chips above the input (accent-2 colour). tblocked runs `command` itself (argv, no shell, in the pane's directory) when a pane shows a prompt in a new directory, and again at a prompt once the answer is 10 s old; the first output line (40 characters at most) is the chip. A chip that exits non-zero or prints nothing is hidden; a run over 2 s is killed. Only panes in the active tab are refreshed, at most one run per chip and directory is in flight, and the cache holds 256 answers. A program shipped in the plugin's folder runs from there. `tb plugin check` runs each chip once in the plugin's folder: not found, over 2 s or undeclared in `permissions.exec` fails; "printed nothing" there is a warning (a chip that needs a repository can't be judged in the plugin folder). The manager's overview lists a plugin's chips.
19. ☑️ **Plugin block actions:** a plugin with `kind = "block-action"` and `[block_action]` (`label`, `when = "always" | "exit_nonzero" | "output_is_json"`) adds a button to the header buttons of finished blocks that match (shown on hover or selection, like the built-in ones). `output_is_json` is a cheap check (starts with `{`/`[` and ends with `}`/`]`); the plugin does the real parsing. Clicking it starts the plugin's process only then, hands it the block (`command`, `output` up to 256 KB, `exit`) and shows its `render target="block"` answer in a panel under the block (label row with ✕, then the view, 40 rows at most, read-only). The process is stopped after the answer, or after 10 s with "did not answer". Also reachable from the keyboard: palette "Block: <label>" and the action `block_action_<n>` (the current block: the selected one, else the last). Results live as long as the block. In tables, a short first column no longer takes all the slack (only a wide name column does).
20. ☑️ **Plugin decorations:** `[[decoration]]` rules (`regex`, `action = "open"`, `count = "<word>"`, `tone`) in any enabled plugin's manifest, applied by tblocked itself (no process). `action = "open"` makes matches links next to the built-in URL and `path:line[:col]` links (never over one of those); a click opens the match in vim, a bare path at its first line. `count` adds a badge to the header of finished blocks: "2 errors" (plural added unless the word ends in s), in the rule's tone (default warn). Counting happens once per finished block, over at most 50,000 lines, and is redone when plugins change. Search highlights still win over links (§14.4). `tb plugin check` reports the rule counts; a rule with neither `action` nor `count` is rejected.
21. ☑️ **⌘F in widget, plugin and manager panes** (§14.3): ⌘F (or the palette's "Search this pane") opens a one-row bar at the top of the pane: the query field, `Aa` and `.*` toggles, a `3 / 12` count, ↑ ↓ and ✕. The view's visible text is searched run by run (a table cell, a stat, a line of text): runs with a match get a highlight, the current one a stronger one, and the pane scrolls to it. ↩ / ⇧↩ or ⌘G / ⇧⌘G step through matches (wrapping), Esc or ✕ closes. In the plugin manager it searches the active tab (`plugin.toml`, source, protocol log). The count is of runs with a match, not of every occurrence. Search-all-panes still covers terminal panes only (§14.3).


## 18. Choices from GitHub issues (branch `issues-15-17`, 2026-12-01)

1. ☑️ **Where keys go while a command runs** (issue #15, your choice "detect + toggle"; replaces the click-only rule of §17 item 12.3): typing ahead stays the default, but the running program gets the keys when
   - it turned off line editing or echo on the tty (raw/cbreak mode or a password prompt: claude, fzf, REPLs, ssh, `sudo`). Read from the PTY master with one `tcgetattr` per output burst, and once 300 ms after the command starts (for programs that go raw silently); or
   - its output stops for 300 ms on an unfinished line ending in `?` `:` `]` `)` `>` (`continue? [y/N] `), unless you are already typing ahead (text in the input or a queued command), so a stalled build can't steal keys mid-word.
   **⌘J** (action `toggle_input`, palette "Keys: running program ⇄ next command") flips between the program and typing ahead; your choice holds until the command ends. Clicking the output still gives the program the keys. The hint under the input names ⌘J; while the program has the keys, the input line shows only if text typed ahead is waiting. Cost: one syscall per output burst plus one 300 ms timer per burst while a command runs; nothing at a prompt.
2. ☑️ **Swap panes from the keyboard** (issue #17): ⌃⇧⌘←→↑↓ (actions `swap_pane_left|right|up|down`, also in the palette) swap the focused pane with its neighbour in that direction (the same neighbour ⌃⇧ arrows would focus). The slots keep their sizes; focus moves with the pane. Not while magnified.
3. ✅ **Dragging panes by the header** (issue #17, demo 08 variant A; your answers 2026-12-01): press a pane header and move 5 pt to start (not on a collapsed strip, not while magnified); the dragged pane dims and a label by the pointer says what the drop does. Esc cancels; a plain click is still a click.
   - **Over another pane:** its four edge zones (split along the diagonals) put the pane on that side: a sibling taking half the target's share when the target's parent splits that way, else the target's slot is split in two. The **centre box (40% × 40%) swaps** the two panes, sizes kept. A filled dashed box shows exactly where the pane lands (for a swap, a second one in accent-2 where the other pane goes).
   - **Tab-edge strips:** within 22 pt of an edge of the pane area, the pane runs along that whole edge with a third of the space.
   - **Onto another tab** in the title bar: the pane moves there, split right of that tab's last pane, and that tab becomes active. A tab emptied this way closes; the shell keeps running.
   - **Onto ＋:** the pane becomes a tab of its own (not for the only pane of a tab).

## 19. Choices from GitHub issues (branch `issue-18`, 2026-12-02)

1. 🟡 **Completion before history** (issue #18): Tab always completes first (paths, commands, then zsh's answer for arguments), so `cd ~/code` + Tab lists the folders there, not the last `cd` from history. The history ghost still shows dimmed and → still accepts it, but Tab never does, not even when completion finds nothing: a history path recorded in another folder (`cd code/programs/tblocked` typed in `~/Public`) doesn't exist from here. A folder zsh lists without its slash (`code`) counts as the same candidate as ours (`code/`), so it doesn't open a menu of one folder twice.

## 21. Files widget (issue #16, branch `feat/files-widget`, 2026-12-10)
(§20 is used by inline images on the `inline-images` branch.)

What you asked for:
1. ✅ **A built-in files pane** (like Wave's directory view) that lists files: rail button `files`, palette "Open widget… → Files", action `widget_files` (and `widget_tab_files`). It starts in the focused terminal's directory (the terminal focused last when a widget has focus), else home.
2. ✅ **Double-click a file to open it in vim in a connected terminal pane.** The first time, a new terminal pane splits off the files pane and runs `vim <file>` there (the `general.editor` setting, default `vim`); the files pane remembers that pane.
3. ✅ **Opening another file saves the current one and opens the new one.** While the vim it started is still running in the connected pane, tblocked types `⌃\ ⌃N :update | edit <file> ↩` into it: ⌃\ ⌃N reaches Normal mode from any mode, `:update` writes the buffer if it changed, then `:edit` opens the new file in the same vim. If the write fails (read-only file, buffer without a name), vim shows the error and stays on the current file, so unsaved work is never dropped. The path is escaped for vim's command line the way `fnameescape()` does it (spaces, `%`, `#`, `|`, quotes …); names with control characters (e.g. a newline) are refused with a toast.

Choices I made (🟡, for you to decide):
4. 🟡 **Same vim, not quit and restart.** Switching files stays in the running vim (`:update | edit`) instead of `:wq` + a new `vim` command. The result on screen is the same and it's faster, keeps vim's undo history and registers, and can't leave a half-started second vim queued if the write fails. The pane's block keeps the first command (`vim a.txt`) as its title.
5. 🟡 **When the connected pane isn't running that vim:** at a prompt (you quit vim), `vim <file>` runs there again; busy with another command, it is left alone and a new connected pane is split off; closed, a new one is made. If its vim is still starting, the click shows "still starting" and does nothing.
6. 🟡 **Clicks:** a single click on a folder (or `..`) goes into it; a single click on a file selects it, a double-click (or ↩) opens it. A second click within the double-click time after entering a folder is ignored, so double-clicking a folder Finder-style goes in one level, not two.
7. 🟡 **Focus after opening** moves to the vim pane (you opened the file to edit it); click the files pane, or use ⌃⇧ arrows, to go back. With the connected pane in another tab, that tab becomes active.
8. 🟡 **Placement:** the new vim pane splits the files pane along its longer side (the usual rule for new panes), so a tall files pane gets vim below it.
9. 🟡 **Keys in the files pane:** ↑↓ (or j k) move, PgUp/PgDn a page, Home/End first/last, ↩ opens (folder or file), → enters a folder, ← or ⌫ goes up (the folder you came from is selected), `r` reads the folder again, `.` shows or hides dotfiles. ⌘F searches the list like any widget. Default key **⌘⌥E** opens the widget (⌥⌘F is taken by filter lines).
10. 🟡 **Layout:** the folder path (accent), then buttons `↻ refresh`, `› terminal dir` (jump to the last terminal's current directory) and `show dotfiles`, then `↰ ..`, folders as `▸ name/`, then files. Folders first, then by name ignoring case. Dotfiles hidden by default, with a "N dotfiles hidden (press . to show)" line. The selection is an accent-tinted row that the pane scrolls to when keys move it.
11. 🟡 **It doesn't follow the terminal's `cd`.** It stays where you browse to (like Wave); `› terminal dir` jumps to the terminal's directory. The folder is saved in the session (`cwd` on the widget leaf), and a layout's files leaf can set `cwd` too.
12. 🟡 **Cost:** no timer, no file watcher. The folder is read (one `read_dir`, at most 5,000 entries; a bigger folder says "showing the first 5000 entries") when the pane opens, when you navigate or refresh, and when the pane regains focus, so new files show up when you come back to it. Idle CPU: zero. Memory: the listing (about 100 bytes per entry, ≤ ~0.5 MB for a capped folder) plus its view. The read runs on the UI thread: instant for local folders, but a stalled network mount would block the UI while it reads (a short-lived thread like the git widget's would avoid that; not done).
13. 🟡 **Editors other than vim** (`general.editor = "hx"` …) open the first file the same way, but can't be switched in place: a toast asks you to quit the editor first.

# tblocked — messaging kit

Source for the site copy, video captions, README blurb and launch posts. Every claim here
traces to `FEATURES.md` (☑️ accepted) or `bench/results.md` (measured, Apple M4, macOS 27,
2026-11-28). **If a claim isn't on this page, don't put it on the site.**
**Terminology:** tblocked is a terminal *emulator* (it emulates a terminal); say "terminal emulator" when naming what it is, "tblocked" when talking about the app, and plain "terminal" only for the environment you work in.


## Name, command, tagline
- **tblocked** — "a blocky terminal emulator". Command: `tb`.
- Hero line: **A terminal emulator made of blocks.**
- Sub line: Native Rust. Every command is a block. Glass themes, real panes, plugins an agent can write in one sitting. No AI, no account, no Electron.
- Short (≤ 80 chars): *A native, block-based terminal emulator for macOS. Lean, glassy, hackable.*
- One-liner for HN/Reddit: *tblocked is a native Rust terminal emulator with Warp-style blocks, Wave-style panes and widgets, and a plugin API simple enough that an agent can write a plugin in a single go. No AI, no Electron.*

## The five USPs (in order of pull)

### 1. Blocks, without the baggage
Each command and its output is one block: exit status, duration, cwd, line count in the header; failed blocks get a red edge.
Re-run, copy output, copy command, fold, filter lines. ⌘↑/⌘↓ to move between blocks.
- **Proof:** no slash commands — the input never intercepts what you type; it is your real zsh through a PTY, with OSC 133 marks finding the blocks.
- **Against:** Warp's blocks need an account and ship AI. Here: none.

### 2. Lean enough to leave open all day
- **0.0 % CPU when settled** (35–65 s idle, 1 pane); ~2.3 wakeups/s (the cursor blink).
- Render only on damage. Widgets in hidden tabs pause; plugins are SIGSTOPped.
- **Search 207,000 lines in 2–12 ms**; `seq 1..1,000,000` in 1.3 s, peak 164 MB, with scrollback capped per pane.
- Native Metal/wgpu — no Electron, no webview, anywhere.
- *Honest footnote (on the site, small):* ~131 MB resident at idle, ~80 MB of it the GPU presentation surface. Don't call it "tiny"; call it "lean and bounded". **No competitor numbers until we have measured them ourselves.**

### 3. Panes and widgets, Wave-style
Splits, magnify (⌘M / double-click header, 340 ms ease), a rail for CPU / memory / network / processes / git / clock widgets with hover crosshairs and sortable tables. Layout templates open a whole workspace with one key (`⌘⌥1`).

### 4. Glass you can actually theme
Ten values make a theme; the rest is derived. Transparency, backdrop blur, mesh gradients. Live theme drawer (⌘,), five presets (glass night, aurora, sunset, paper, ember), hot-reloaded `config.toml`.

### 5. Plugins an agent can write
A plugin is a folder with `plugin.toml` and any program that speaks **newline-delimited JSON on stdin/stdout** — Python, bash + jq, TypeScript. No SDK, no ABI, no crash can take tblocked down.
`tb plugin new` → `tb plugin check` → `tb plugin schema` lets an agent scaffold, validate and fix a plugin without a human. Plugins add **widgets, palette commands, context chips, block actions and output decorations**. Hot reload on save.
- Measured: a Python widget plugin costs ~5 MB and 0.0 % CPU.

## Supporting points (feature grid)
- Sticky block headers; long-output auto-fold (first 12 / last 8 lines).
- ⌘F search with regex, case, scope; failed / slow / directory filters; search across all panes; filter lines inside one block.
- Typing ahead while a command runs; ghost suggestions; zsh completion; undo/redo in the editor.
- `path:line:col` links open in vim; URLs clickable.
- Command palette (⌘⇧P) with ranked fuzzy match and two-step entries.
- Session restore: tabs, splits, sizes, tab names.
- Full keybinding list in-app (⌘/), all remappable.

## Who it's for / not for
- **For:** people who live in zsh on a Mac, like blocks and panes, care what their terminal emulator costs, and want to bend their tools.
- **Not for (say it):** Linux/Windows (macOS only for now), people who want AI built into the emulator (there is none, by design), anyone who needs a signed, notarized installer today.

## Availability & license (say it plainly)
- macOS, Apple Silicon. Early: not notarized for now: Open Anyway in System Settings → Privacy & Security, or `xattr -dr com.apple.quarantine /Applications/tblocked.app`.
- Source-available under **PolyForm Noncommercial 1.0.0**: free for personal use; not OSI "open source". Never call it open source.
- Plugin runtimes: plugins need whatever they're written in (macOS ships python3 only with the Xcode command-line tools).

## Video set (all recorded from the real app)
| # | title | length | shows | captions |
|---|---|---|---|---|
| 0 | **Hero loop** | 12 s, silent loop | type, run, blocks pile up, split, magnify, theme swap | "A terminal emulator made of blocks." |
| 1 | **Blocks** | 20 s | run a failing command, red edge, re-run, fold a long output, ⌘F search | "Every command is a block." |
| 2 | **Panes & widgets** | 20 s | split, rail widgets, magnify, layout open | "Your whole workspace, one key." |
| 3 | **Glass** | 15 s | theme drawer, presets, sliders live | "Ten values. Infinite glass." |
| 4 | **Plugins** | 25 s | `tb plugin new`, edit 20 lines, hot reload, widget appears | "Written by an agent. Running in seconds." |
| 5 | **Lean** | 15 s | Activity Monitor next to tb: ~0 % CPU, `seq 1 1000000` | "0.0 % CPU when nothing happens." |

Formats per video: 1920×1080 mp4 (H.264) + webm for the site, a looping GIF for README/social, a poster frame. Silent with burned-in-free captions (the site overlays captions in HTML so they stay editable and accessible).

## Other materials
- README top section (hero GIF, USPs, install, license).
- Social card 1200×630 (logo + tagline + glass screenshot).
- Launch post drafts: Show HN, r/rust, r/commandline, a short X/Mastodon thread.
- Screenshots: one per theme preset (`tb --snapshot`).

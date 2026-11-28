# tblocked

A personal, native terminal emulator in **Rust**: block-based like Warp, with widget panes and keybindings like Wave Terminal, glassy and themeable, extensible through agent-written plugins, and **lean on RAM, CPU and GPU**.

**Status:** design phase done. Architecture in `ARCHITECTURE.md` (agreed 2026-11-28). **Phase 0 (skeleton + baseline) built on branch `phase-0`**; baseline numbers in ARCHITECTURE §15.3 (135 MB idle accepted for now; ~78 MB of it is wgpu's Metal presentation cost, to revisit). **Phase 1 (blocks, shell integration, editor) built on branch `phase-1`**; numbers in ARCHITECTURE §15.4. **Phase 2 (tabs, splits, magnify, rail, config.toml + hot reload, themes + theme drawer, session restore) built on branch `phase-2`**; numbers in ARCHITECTURE §15.5, its choices (FEATURES §15) accepted 2026-11-28. **Phase 3 (folding, sticky headers, block selection, search + filters, search all panes, line filters, links → vim, zsh completion, total scrollback cap) built on branch `phase-3`**; numbers in ARCHITECTURE §15.6, its choices (FEATURES §16) accepted 2026-11-28. Next: Phase 4. Licensed under PolyForm Noncommercial 1.0.0 (`LICENSE`).

## Key files
- `FEATURES.md`: **the spec, the source of truth for what to build.** Status markers: ✅ decided · ☑️ accepted (shown in a demo, no objection) · 🟡 proposed · ❓ open · ❌ rejected.
- `ARCHITECTURE.md`: how to build it: crates, data model, blocks vs emulation, shell bootstrap, input routing, rendering, threads, plugin host, measurement plan, phasing. 🟡 until approved.
- `HANDOVER.md`: the reference demo and its caveats, technical risks, suggested phasing, first steps for the architecture work.
- `demos/07-tblocked.html`: **the integrated reference demo**, every agreed feature in one app. Use it for look, feel and interactions; the § button in its rail labels regions with their FEATURES section. It is generated from `demos/src-07/` (`python3 demos/src-07/build.py demos`), so edit the parts there. The browser reserves some ⌘ keys, so the demo also accepts ⌥; the real keybindings are in FEATURES §12.
- Code: a cargo workspace (`crates/tb-*`, binary in `src/main.rs`). `cargo run` starts the terminal; `cargo test --workspace` (includes a real-zsh end-to-end test in `crates/tb-shell/tests/zsh.rs`); `scripts/measure.sh` records resource numbers into `bench/results.md`. `tblocked --action <name>… --run <cmd>… --type <text> --exit-after <s> --stats --snapshot <png>` drives the app headlessly-ish for measurements and visual checks (`--action` dispatches keymap actions like `split_right`, `magnify`, `theme_drawer` at startup; `--then` dispatches actions like `search`, `select_prev_block`, `filter_lines` once the `--run` commands are done; `--run` repeats, one block each, in the pane focused afterwards; `--type` feeds keys to the editor once the shell is idle). These flags imply `--no-session`; use `--config <path>` to avoid reading `~/.config/tblocked/config.toml`. With the screen locked the window is occluded: snapshots still work, but no frames are presented, so graphics memory is not representative.
- `demos/archive/`: demos 01–06, the earlier topic deep-dives (historical, partly superseded).

## Working with this user
- **Demo first.** For any new or unclear UX feature, build a self-contained HTML demo in `demos/` (next number: `08-…`) as a local file, or extend 07 via `demos/src-07/`, ask focused numbered questions, then record the outcome in `FEATURES.md` with the right status marker. Don't publish demos as artifacts.
- **Wave conventions first** for hotkeys and UX, then iTerm2 and Warp.
- **Resource budget is a hard requirement.** Whenever a feature or a technical choice would noticeably raise RAM, CPU or GPU use, say so up front, with a rough cost and a cheaper alternative. Render only on damage, native only (no Electron or webview), pay only for what's visible, bounded memory.
- **No built-in AI features.**
- Editor for "open in editor" is **vim**. Shell is **zsh**. Platform is macOS (whether other platforms matter is still open).
- Plugins are written by agents. Favor whatever makes plugins easy for an agent to write, test and validate (NDJSON over stdio, `plugin.toml`, `tblocked plugin check`).
- Get the user's approval on architecture before writing code. Git repo on `main` (baseline = end of the design phase); commit only when the user asks.
- Keep spec decisions honest: don't upgrade 🟡 / ☑️ to ✅ without the user saying so.

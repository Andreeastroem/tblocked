# Handover: from feature design to Rust architecture

_Written 2026-11-27 at the end of the design phase._

## Where we are
The feature design phase is done. The user and Claude worked out what tblocked should be through six topic demos, then merged them into one integrated reference demo (`demos/07-tblocked.html`). The result is recorded in **`FEATURES.md`**, the source of truth for what to build.
**No Rust code exists yet.** The next phase is to **design the Rust architecture**, agree it with the user, and then build in phases.

### Read in this order
1. `CLAUDE.md`: how to work with this user (short).
2. `FEATURES.md`: what to build. Mind the status markers (✅ decided · ☑️ accepted · 🟡 proposed · ❓ open), §11 resource budget, §13 open questions and **§14 interaction model** (Esc layering, one overlay at a time, search scope, highlight precedence, pane header and top). §14 drives the focus and input-routing design.
3. This file: the reference demo, the technical risks the architecture must answer, a suggested phasing, and the first steps.
4. Open **`demos/07-tblocked.html`** in a browser whenever you need to see how a feature looks or how features interact. Turn on **§** in the rail to label each region with its FEATURES section.

---

## The reference demo: `demos/07-tblocked.html`
**One integrated demo showing every agreed feature working together. It is the reference for look, feel and interaction.**
**`FEATURES.md` is the reference for rules and decisions.** If they disagree, the spec wins; tell the user about the mismatch.

What's in it:
- Tabs, a resizable split tree, magnify, and the rail. The rail's bottom section holds the **layouts** and **theme** drawers (only one open at a time).
- Terminal panes using the full blocks engine:
  - sticky headers, folding, ⌘F search with filters (remembered per pane, with the header chip), ⌥⌘F line filter, scrollbar markers;
  - plugin chips and decoration badges;
  - vim links: clicking `src/term.rs:42:9` opens a fake vim full-screen, Esc stays in vim, and `:q` quits. `top` is the other full-screen app.
- Widgets with graph hover.
- The plugin host (simulated) with six example plugins, the plugin manager, the json-table block action and the `tblocked plugin …` CLI.
- The command palette (ranked fuzzy matching, two-step entries, plugin entries), ⌘⇧F (terminal panes only), and ⌘F in every pane type.
- Layout templates: open, delete with undo, save tab as layout, startup layout.
- The §14 rules: Esc closes one layer per press, one overlay at a time, pane header with a ⋯ overflow at narrow widths.

Caveats:
- The JS is throwaway. Read it for **behavior and look**, never as architecture guidance.
- The browser reserves some ⌘ keys, so the demo also accepts ⌥ (⌥T ⌥W ⌥N ⌥M ⌥P ⌥, ⌥1–9; ⌥L opens the layouts drawer, ⌥S the spec labels). The real bindings are in FEATURES §12 and in the demo's **?** overlay.
- Shell output, system stats and plugin processes are all faked.
- It is **generated**: edit the parts in `demos/src-07/` and rebuild with `python3 demos/src-07/build.py demos`. The build reuses sections of the archived demos 03 and 05.

**`demos/archive/`** holds demos 01–06, the topic deep-dives the decisions came from. They are historical; some behaviors were superseded (e.g. ⌘⇧F, the sidebar, the layouts panel). Use 07.

---

## What the architecture must support (from the spec)
- Several **tabs**, each holding a **split tree** of panes (terminal | built-in widget | plugin widget). The tree must be serializable, because layout templates and save-tab-as-layout read and write it as TOML.
- A **terminal pane** = PTY + zsh + shell integration + a **list of blocks** + our own **input editor** + a full-screen (alt-screen) mode.
- **One focus and layer model for the whole app** (FEATURES §14): a stack of app-level layers (palette, overlays, menus, drawers) above per-pane layers (search bar, line filter, block selection, magnify), with full-screen apps receiving Esc. Design this together with the input-routing state machine (risk 2 below).
- **Per-pane UI state:** remembered filters, search text, auto-fold flag, selection, per-block fold and line-filter state.
- **Cross-pane features:** search all panes, and context (cwd/git of the active terminal) sent to plugins and chips.
- **Theme:** about 10 input values, derived tokens, glass blur over a cached background texture, magnify modal animation.
- **Plugin host:**
  - child processes speaking NDJSON;
  - a visible-only lifecycle;
  - hot reload;
  - per-plugin logs (ring buffer);
  - a view-node renderer;
  - manifest-declared contributions: palette entries, chips, decoration regexes.
- **Render-on-damage everywhere** (FEATURES §11). Measure the resource baseline from the very first build.

## Technical risks: the architecture must answer these
These are the questions with the most impact. They are listed as options, not decisions. Investigate, recommend, and get the user's agreement.

1. **How blocks map to terminal emulation.**
   - Option A: one grid per pane, with blocks as marked row ranges (from OSC 133 A/B/C/D).
   - Option B: a separate grid for each block's output (Warp is publicly known to do something like this).
   - This affects reflow on resize, folding, filtering, search and the scrollback cap.
   - Alt-screen apps need a classic full grid either way.
   - Consider reusing an existing VT parser/grid (e.g. `vte`, or `alacritty_terminal`) rather than writing one.
2. **Input routing while a command runs.**
   - At the prompt, keys go to *our* editor.
   - While a block runs, interactive programs (ssh, python REPL, `sudo` password, `read`, fzf without the alt screen) need **raw keystrokes going to the PTY**.
   - Define the mode switch: the OSC 133 C/D marks, the alt screen, bracketed paste, and how Ctrl+C / Ctrl+D / Ctrl+Z behave.
3. **zsh shell integration and bootstrap.**
   - How to inject hooks without touching the user's dotfiles (e.g. a `ZDOTDIR` shim that sources their real config, then adds `precmd`/`preexec` hooks emitting OSC 133 + OSC 7).
   - How to hide or replace PS1, since our editor shows `❯`.
   - How to submit commands, including multi-line ones (bracketed paste? `print -z`?).
   - How to get git info cheaply.
4. **Tab completion** (FEATURES §13.3, open): our editor replaces ZLE, so completions need a source.
5. **Rendering stack and UI framework.**
   - Most likely: `winit` for the window, `wgpu` for the GPU, and a text stack (e.g. `cosmic-text` / `glyphon`, or `swash`).
   - The big decision is how to build the UI chrome (tabs, panes, palette, overlays, widgets, plugin views): a hand-rolled retained layer on wgpu, or a framework (iced, egui, gpui, vello-based…).
   - Judge each option on: render-on-damage and idle cost, custom blur/glass and animation, text quality, and how much it fights a terminal grid.
   - Measure, don't assume.
6. **Threads and IO.** PTY readers, plugin stdio, file watching and background search. Choose between plain threads plus channels, mio/polling, or an async runtime. A default multi-threaded runtime spawns a thread per core; weigh that against the resource budget.
7. **Plugin permissions enforcement.**
   - The manifest declares `exec`, `net`, `context`, `terminal`, `open_url`.
   - `context`, `terminal` and `open_url` go through our own protocol, so they are easy to enforce.
   - `exec` and `net` are OS-level. Truly enforcing them on macOS is hard (`sandbox-exec` is deprecated).
   - Decide with the user whether v1 enforces only the protocol-level permissions, treats exec/net as declared-and-audited (`plugin check` watches child processes and connections during the soak test), or does more.
   - Don't promise a sandbox we can't deliver.
8. **Config and hot reload:** `serde` + `toml`, with a file watcher (`notify`). Changes apply live: theme, keybindings, layouts.
9. **System stats:** e.g. the `sysinfo` crate. Refreshing the process list costs real CPU, so refresh it only for visible widgets, every 2s or slower.

## Suggested workspace shape (a proposal to discuss, not decided)
```
tblocked/
  crates/
    tb-pty/        PTY spawn, resize, IO
    tb-shell/      zsh integration scripts + OSC 133/7 handling
    tb-term/       VT parsing, grids, blocks, alt screen, scrollback cap, search index
    tb-layout/     tabs + split tree, (de)serialization for layout templates
    tb-config/     config.toml schema, theme derivation, hot reload
    tb-render/     wgpu renderer: text, glass/background, animations, damage tracking
    tb-ui/         chrome: pane headers, rail, palette, overlays, input editor, view-node renderer
    tb-widgets/    built-in widgets (sysinfo)
    tb-plugin/     protocol types (shared with the CLI), host, lifecycle, manifest, checker
  src/main.rs      app binary + `tblocked plugin …` CLI
```

## Suggested phasing (confirm with the user, FEATURES §13.2)
- **Phase 0, skeleton and baseline.**
  - A window, a render-on-damage loop, and one PTY running zsh drawn as a plain classic terminal grid.
  - **Measure idle RSS, idle CPU and wakeups/sec**, and record them. Every later phase gets compared against this.
- **Phase 1, the core identity.** Shell integration, blocks, the input editor (Warp-style editing, ghost suggestions, history), full-screen mode, and raw input while commands run.
- **Phase 2, layout and look.** Tabs, the split tree, resizing, magnify, keybindings, `config.toml`, themes with glass and gradients, hot reload.
- **Phase 3, blocks power features.** Sticky headers, folding, search and filters, search all panes, line filter, scrollbar markers, decorations (links → vim).
- **Phase 4, extensibility.** Built-in widgets, the plugin host and protocol v1, the plugin manager and CLI, the palette, layout templates.

## First steps for the new session
1. Read `CLAUDE.md` and `FEATURES.md` (and this file).
2. Ask the user the open questions that shape the architecture: **platforms**, **v1 scope / phasing**, **tab completion**, **plugin permission enforcement level**, and **session restore**.
3. Investigate the risks above: look at crate options and prior art (Alacritty, WezTerm, Ghostty, Warp's public write-ups). Then write **`ARCHITECTURE.md`**: the data model (pane / block / grid), threads, render loop, the input-routing state machine, the shell integration bootstrap, the plugin host, crate layout, and the resource measurement plan.
4. Get the user's approval on `ARCHITECTURE.md` before writing code. Keep the demo-first habit for any *new* UX question that comes up (`demos/08-…`, or extend 07 via `demos/src-07/`).
5. The project is a git repository on `main`, and its first commit is the design-phase baseline. Commit only when the user asks.

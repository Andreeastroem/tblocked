# tblocked — architecture

_Draft 2, 2026-11-28. All §17 questions answered by the user; awaiting a final go-ahead for Phase 0._

This document is about **how** to build tblocked. `FEATURES.md` decides **what** to build, and it wins if the two disagree.
Status markers are the same as in the spec:
- ✅ decided by the user
- 🟡 proposed by Claude, awaiting approval
- ❓ open

The questions to answer are collected in §17.

---

## 0. Inputs (decided)
- ✅ **macOS only for v1, portable core.** Everything OS-specific goes through `tb-platform` (§3).
- ✅ **Tab completion is hybrid:** our own completion for paths, commands and history, plus the live zsh for arguments (§8).
- ✅ **Plugin permissions:** the protocol-level ones are enforced; `exec` and `net` are declared and audited (§11.4).
- ✅ **Session restore** brings back the layout and cwds, with fresh shells (§12.4).
- Toolchain: Rust is **not installed** on the dev machine (an Apple M4 with 10 cores and 16 GB). Phase 0 starts with `rustup` (stable).

## 1. The main choices at a glance
| # | question (HANDOVER risk) | proposal |
|---|---|---|
| 1 | blocks vs emulation | 🟡 **One live emulator per pane plus frozen blocks.** `alacritty_terminal` emulates the *running* command. Lines that become immutable are frozen into a compact per-block store (text + style runs, about 1.1 B/char instead of 24 B/cell). Finished blocks never touch the emulator again. |
| 2 | input routing | 🟡 **Three modes per terminal pane, driven by OSC 133 and the alt screen:** `Editing`, `Running` and `FullScreen`. Keys go to our editor in `Editing` and raw to the PTY in the other two. ⌘ shortcuts never reach the PTY. |
| 3 | zsh bootstrap | 🟡 **A `ZDOTDIR` shim** sources the user's real dotfiles, then adds hooks. Commands are submitted through a **private key sequence and a per-pane command file**, which handles multi-line commands exactly and bypasses paste magic. |
| 4 | completion | ✅ hybrid. 🟡 The zsh half is an `fzf-tab`-style `compadd` capture inside the live shell, with results returned through a private OSC. |
| 5 | UI stack | ✅ **A hand-rolled retained UI** on `winit` + `wgpu` + `cosmic-text`/`swash`, with our own glyph atlas and an instanced cell renderer. No UI framework. Rendering sits behind a backend-neutral scene (§3.1), so it can be swapped later. |
| 6 | threads | 🟡 **No async runtime.** The main/UI thread, **one IO thread** (kqueue via `polling`) for every PTY and plugin pipe, one lazily started worker thread, and the FSEvents thread. About 4 threads when idle. |
| 7 | plugin permissions | ✅ as decided. 🟡 Audit via process groups plus `libproc` during `plugin check`. |
| 8 | config | 🟡 `serde` + `toml` to read, **`toml_edit` to write** (keeps the user's comments), and `notify` to watch. |
| 9 | system stats | 🟡 `sysinfo` with targeted refreshes on the worker thread, only while a widget that needs them is visible. |

---

## 2. Process and thread overview
```
                     ┌──────────────────────── tblocked process ────────────────────────┐
  keyboard/mouse ──▶ │ MAIN / UI THREAD (winit event loop, ControlFlow::Wait)            │
                     │  App state · layer stack · key routing · editor · layout          │
                     │  damage → rebuild dirty pane draw lists → wgpu draw → present     │
                     │        ▲ EventLoopProxy (coalesced: ≤1 pending wake)              │
                     │        │                                                          │
                     │ IO THREAD (polling/kqueue)                                        │
                     │  PTY master fds ──read──▶ OSC splitter ──▶ Term (alacritty)       │
                     │                                      └──▶ BlockStore (freeze)     │
                     │  plugin stdout/stderr ──▶ NDJSON framing ──▶ msg queue → UI       │
                     │  child exit (EVFILT_PROC) · queued PTY/plugin writes              │
                     │                                                                   │
                     │ WORKER THREAD (spawned on demand, exits after 30s idle)           │
                     │  search / search-all-panes · history load · sysinfo · git status  │
                     │  chip commands · decoration counts on big blocks · plugin check   │
                     │                                                                   │
                     │ FSEVENTS THREAD (notify) config.toml · plugin dirs                │
                     └───────────────────────────────────────────────────────────────────┘
   children: one zsh per terminal pane (PTY) · plugin processes (pipes, own process group)
```

---

## 3. Crate layout
🟡 This is a cargo workspace. Arrows show dependencies. The pure crates (no GPU, no window) are unit-testable and run headless in CI.

```
tblocked/
  crates/
    tb-platform/  macOS seam: PTY open/spawn (rustix), vibrancy (objc2-app-kit), open URL,
                  process info (libproc), key-name mapping. Linux impl later.
    tb-io/        the IO thread: one kqueue loop (polling) for PTYs and plugin pipes,
                  queued writes. Sources are trait objects owned by their crates.
    tb-term/      OSC splitter, Term wrapper, block model, BlockStore (frozen lines),
                  wrap/height index, search engine, decoration matching.        [pure]
    tb-shell/     zsh integration scripts (include_str!), ZDOTDIR materialization,
                  submit + completion protocol (encode/decode).                  [pure]
    tb-editor/    input editor model: buffer, graphemes, word motions, undo,
                  history + ghost suggestion, local completion.                  [pure]
    tb-layout/    tabs, split tree, sizes, close-gives-space-back, (de)serialize
                  to layout-template TOML, session file.                         [pure]
    tb-config/    config.toml schema + defaults, theme derivation (10 → tokens),
                  keymap parsing, toml_edit writer, validation errors.           [pure]
    tb-plugin/    protocol v1 types + ViewNode (serde + schemars), manifest,
                  permission checks, host (process lifecycle), checker.          [pure-ish]
    tb-widgets/   built-in widget collectors (sysinfo, git, clock) → ViewNode.
    tb-app/       App, Tab, Pane state, layer stack, key routing, Actions, keymap.
                  Takes our own InputEvent type (not winit's); draws nothing.     [pure]
    tb-scene/     backend-neutral display list: rects, rounded rects, glyph runs,
                  cell grids, images, blur/backdrop regions, clips, per-pane layers. [pure]
    tb-ui/        layout + chrome components (headers, rail, palette, drawers,
                  overlays), view-node renderer: App state → Scene.              [pure]
    tb-render/    the only wgpu crate: Scene → GPU. Glyph atlas, cell pipeline,
                  SDF quads, gradient, blur, magnify compositor, damage replay.
  src/main.rs     binary: winit window + event loop glue (winit events → InputEvent,
                  Scene → tb-render), or `tb plugin …` CLI (no window).
```
Notes:
- **The plugin protocol types sit in `tb-plugin` and do not depend on UI code**, so the CLI (`plugin check`, `plugin schema`) and the host share exactly one definition. `schema.json` is generated from these types with `schemars`, so the docs can never drift from the code.
- The handover suggested `tb-pty`. It is folded into `tb-platform`, since PTY spawning is the most OS-specific part.

### 3.1 Rendering is decoupled
✅ The user asked for this (2026-11-28). The rule: **only `tb-render` knows about wgpu, and only `src/main.rs` knows about winit.** Everything else talks in our own types.
```
winit event → main.rs → InputEvent → tb-app (state changes, sets dirty flags)
                                         ↓
                          tb-ui builds a Scene for dirty panes (cached per pane)
                                         ↓
                          tb-render draws the Scene with wgpu → present
```
What a swap would cost later:
| swap | what changes | what survives |
|---|---|---|
| another GPU backend (e.g. Metal directly, or a CPU renderer for tests) | rewrite `tb-render` only | everything else |
| another windowing library | rewrite the glue in `src/main.rs` | everything else |
| a whole UI framework (e.g. `gpui`) | `tb-ui`, `tb-render` and the glue; the framework would own layout and drawing | `tb-app` (state, routing, actions), `tb-term`, `tb-editor`, `tb-shell`, `tb-layout`, `tb-config`, `tb-plugin`, `tb-widgets`: most of the code |

Bonus: because `tb-ui` emits a plain Scene, UI tests can assert on the Scene (e.g. "the search chip shows `8 hidden`") without a GPU or window.

---

## 4. Data model
```rust
struct App {
    tabs: Vec<Tab>, active_tab: TabId,
    overlay: Option<AppOverlay>,        // §7: at most one (mutually exclusive, §14.2)
    config: Arc<Config>, theme: Theme,  // Theme = derived tokens
    keymap: Keymap, actions: ActionRegistry,
    plugins: PluginHost, toasts: Vec<Toast>, ...
}
enum AppOverlay { Palette(PaletteState), SearchAll(SearchAllState), Menu(MenuState), Drawer(DrawerKind) }

struct Tab { id, tree: SplitTree, focused: PaneId, magnified: Option<MagnifyState>,
             last_terminal: Option<PaneId> }          // context for git widget + plugins

struct SplitTree { nodes: Arena<Node>, root: NodeId }
enum Node { Split { dir: Row|Col, children: Vec<(NodeId, f32 /*share*/)> },
            Leaf  { pane: PaneId, split_from: Option<PaneId> } }   // §2 "space goes back"

struct Pane { id, title, kind: PaneKind, ui: PaneUi }
enum PaneKind { Terminal(TerminalPane), Widget(WidgetPane), Plugin(PluginPane), PluginManager(..) }
struct PaneUi {                          // per-pane UI state, survives search bar close (§4)
    search: SearchState,                 // last text, toggles, results
    filters: BlockFilters,               // remembered → header chip
    auto_fold: bool, scroll: ScrollPos,
    layers: PaneLayers,                  // §7: line filter, search bar, block selection
}
```

### 4.1 Terminal pane
```rust
struct TerminalPane {
    pty: PtyHandle,                       // master fd, child pid, size
    shared: Arc<Mutex<TermShared>>,       // written by IO thread, read by UI thread
    editor: Editor,                       // tb-editor (UI thread only)
    mode: InputMode,                      // Editing | Running | FullScreen | Classic
    cwd: PathBuf, git: Option<GitHead>,
}
struct TermShared {
    term: alacritty_terminal::Term<..>,   // VT state + the live grid (running block only)
    phase: ShellPhase,                    // Startup | Prompt | Input | Output | NoIntegration
    blocks: BlockStore,
    dirty: PaneDirty,                     // bitflags: CONTENT | BLOCKS | CWD | MODE | TITLE
}
```

### 4.2 Blocks and the block store
```rust
struct BlockStore { blocks: VecDeque<Block>, bytes: usize, cap: usize, next_id: BlockId }
struct Block {
    id, command: String, cwd: PathBuf, started: Instant, duration: Option<Duration>,
    exit: Option<i32>,
    out: Arc<FrozenLines>,       // immutable once finished; shared with search thread
    live: bool,                  // still running → tail rows come from Term
    fold: FoldState, line_filter: Option<LineFilter>,
    deco: DecoSummary,           // "1 error" counts, computed once on finish
    plugin_results: Vec<PluginBlockResult>,
}
struct FrozenLines {             // logical (unwrapped) lines
    text: String,                // all lines concatenated, no '\n'
    line_start: Vec<u32>,        // byte offset of each line
    line_width: Vec<u32>,        // display width in cells → wrap count = ceil(w / cols)
    styles: Vec<StyleRun>,       // (byte_offset, StyleId) run-length; StyleId → palette table
    hyperlinks: Vec<LinkSpan>,   // OSC 8
}
```
- **Memory:** about 1.1 bytes per character of output, against 24 bytes per cell in a terminal grid. With the cap (§15) this keeps scrollback bounded and small.
- **Reflow on resize is O(lines) integer work.** Each line's display width is stored, so a new width only needs `ceil(width / cols)` per line and a prefix sum per block. A block's height index is rebuilt lazily, for visible blocks first. One million lines take under 1 ms.
- **Folding, line filter, search and decorations all work on logical lines.** That is what users mean by a "line", and these features don't depend on the window width.

---

## 5. Terminal emulation and blocks (risk 1)
### 5.1 Options
| | A: one grid per pane, blocks = row ranges | B: a grid per block (Warp-like) | **C: live grid + frozen blocks** 🟡 |
|---|---|---|---|
| reflow | the whole scrollback reflows, and row marks drift through the reflow | per block, but every block is a full grid | the live grid reflows itself; frozen blocks re-wrap from stored widths |
| memory | 24 B per cell for all scrollback | 24 B per cell per block, plus the per-grid overhead | 24 B per cell only for the **screen**; 1.1 B/char for everything else |
| cap / eviction | evicts lines from the top, cutting blocks in half | drop whole blocks | drop whole blocks; a giant block keeps its head and tail (§15) |
| fold / filter / search | have to map rows back to blocks | natural | natural (logical lines) |
| alt screen | native | needs a separate grid | native (the live `Term` has it) |

### 5.2 How C works
1. **OSC splitter (IO thread).** A `memchr` scan for `ESC ]` finds OSC 7, OSC 133 and our private OSC 6973 (§6). These are cut out of the stream, and the other bytes go to `Term` unchanged. A sequence split across `read()` calls is buffered, up to 4 KB.
   - Why this is needed: vte's OSC handler covers 0/2/4/8/10–12/22/50/52/104/110–112 and only logs everything else as unhandled, so OSC 7 and OSC 133 would never reach `Term`. This was verified in the vte 0.15 source.
2. **Phase machine.** The marks drive the phases:
   - `A` → **Prompt** phase, then `B` → **Input** phase. Bytes in both phases are fed to `Term`, so its VT state stays correct, but the rows are thrown away. The prompt is hidden anyway (§6.3), and the echo of the command is already known.
   - `C` → **Output** phase:
     - clear `Term`'s screen and history, and move the cursor home;
     - open a new `Block`, marked `live`;
     - the editor hides and `InputMode` becomes `Running`.
   - `D;<exit>` → freeze the remaining screen rows into the block, set the exit code and duration, mark it finished and clear the grid.
3. **Incremental freezing.** A program can only rewrite the **visible screen**. Once a line has scrolled into `Term`'s history it can never change. After each IO batch the IO thread therefore:
   - copies the history rows into the live block's `FrozenLines`, joining rows on `WRAPLINE` into logical lines and keeping one pending partial line;
   - calls `grid.clear_history()`.
   
   As a result `Term` never holds more than one screen. `scrolling_history` is set to a small buffer (e.g. 2,000 rows) so a burst between two drains is never lost.
4. **Rendering a live block** draws the frozen lines followed by the `Term` screen rows, up to the last non-blank row or the cursor. Progress bars (`\r`), colours, `fzf --height` and other cursor tricks are drawn correctly because they come from the real grid.
5. **Alt screen** (`DECSET 1049` and friends) switches the pane to `FullScreen`, and the `Term` grid is drawn over the whole pane body (§14.5). When the app exits, the block carries on.
6. **Without integration** (no `A` within 3 s of spawning, or the user ran `exec bash`), the pane falls back to `Classic`: a plain terminal with normal scrollback in `Term` (10k rows) and raw input. This degrades gracefully instead of breaking.
7. **Nested shells** (ssh, `sudo -s`, docker exec) produce no marks, so their whole session is one long running block with raw input. That is the same as Warp without "warpify". Remote integration is out of scope for v1.
8. **⌘K / `clear`.** ✅ ⌘K drops every block. The editor never intercepts typed text (no slash commands), so `clear` runs in the shell like any other command.

### 5.3 Why alacritty_terminal
- `alacritty_terminal` 0.26 is mature and fast, and Zed's terminal uses it too. It brings the alt screen, reflow, wide characters, kitty keyboard mode flags and the OSC 52 clipboard.
- We use only `Term` + `vte`, **not** its `EventLoop` or `tty` modules: we own the threads and the PTY.
- Alternatives:
  - `libghostty-vt` 0.2: Ghostty's VT core through Rust bindings. It supports semantic prompts natively, but it is young, community-maintained and needs a Zig toolchain.
  - `termwiz`, from WezTerm: heavier.
- `tb-term` wraps the emulator behind a small `Emulator` trait (feed bytes, resize, read rows, modes), so Ghostty's core could replace it later.

---

## 6. zsh integration and bootstrap (risk 3)
### 6.1 Bootstrap without touching the user's dotfiles
- tb-shell writes its scripts to `~/Library/Application Support/tblocked/shell/zsh/`, versioned: they are rewritten when the content hash changes.
- zsh is spawned as a **login shell** (`zsh -l`, the macOS terminal convention) with these variables:
  - `ZDOTDIR=<our dir>`
  - `TBLOCKED_USER_ZDOTDIR=${ZDOTDIR:-$HOME}`
  - `TBLOCKED_PANE=<id>`
  - `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=tblocked`
- *(As built in Phase 1, simpler than first planned.)* Our only file is `.zshenv`. It **sets `ZDOTDIR` back** to the user's value first, so zsh then reads the user's own `.zprofile`, `.zshrc` and `.zlogin`, and nested `zsh` behaves normally. It sources the user's `.zshenv`, then, for interactive shells, our `tblocked.zsh`.
- `tblocked.zsh` sends `OSC 6973;hello` at once and queues an init function on `precmd`. At the first prompt (after `.zshrc`) the init binds the submit key, writes the names file, reports `$HISTFILE` and appends our hooks last.
- Ghostty uses this same technique.

### 6.2 Hooks
- `precmd`, appended **last** so it runs after p10k or starship:
  - emit `OSC 133;D;$?`, `OSC 7;file://$HOST$PWD` and `OSC 133;A`;
  - set the prompt (below).
- `preexec`: emit `OSC 133;C`.
- `chpwd`: emit `OSC 7`. The host reads `.git/HEAD` itself (§6.5).
- `OSC 133;B` is carried by `PS1` itself (our `PS1` is just that mark), so no `zle-line-init` widget is touched. If a theme overrides `PS1` after us, `B` is missing, which is harmless: Prompt and Input are handled alike.
- `PS2` carries `OSC 6973;cont`: a submitted command was incomplete (open quote, `for` without `done`). The host sends `^C` and puts the text back into the editor with a notice.
- `PATH` is sent (`OSC 6973;path`) whenever it changed, for command completion.
- Private **OSC 6973** carries our own messages: completion results, the submit acknowledgement and the integration version.

### 6.3 Prompt
- `PS1` and `RPS1` are set to empty strings in our `precmd`, after the user's theme hooks.
- The prompt the user sees is our editor with `❯`, plus the chips.
- p10k's instant prompt and similar startup output are swallowed by the Startup phase. That output goes into a hidden "shell startup" pseudo-block, which is shown only when it contains something other than prompt noise, e.g. an error from `.zshrc`.

### 6.4 Submitting commands
🟡 Submission is a **private trigger key plus a command file**:
1. The host writes the exact command text to `$TMPDIR/tblocked-$UID/<pane>/cmd`. The directory has mode 0700, and the file is written atomically.
2. The host sends the trigger sequence `ESC [ 6973 ~` to the PTY. Our integration binds it with `bindkey` to the widget `_tb_submit`.
3. `_tb_submit` runs `BUFFER="$(<$file)"; zle .accept-line`.

Why this over bracketed paste:
- Multi-line commands arrive byte-exact.
- It bypasses `bracketed-paste-magic` and `url-quote-magic`.
- Any typeahead in ZLE's buffer is replaced instead of being prepended.
- zsh still writes the command to the user's normal history.

Known limitation: keys typed while a command runs go to the PTY (§7). If the command ends before they are read, zsh reads them into its own buffer, and our next submit discards them. Warp behaves the same way.

### 6.5 Cwd and git, cheaply
- The cwd comes from OSC 7.
- **The git branch is read by the host**: walk up from the cwd to find `.git`, then read `HEAD`. That is a single file read with no process.
- FSEvents watches `.git/HEAD` of the focused pane's repo, so a checkout updates the chip.
- Dirty state and ahead/behind come from `git status --porcelain=v2 -b`, run on the worker thread, **only while the git widget is visible**, at most every 2 s and on `precmd`.

---

## 7. Focus, layers and input routing (risk 2 + FEATURES §14)
### 7.1 Layers
- **App level:** `App.overlay: Option<AppOverlay>`. It is a single slot, so **"one overlay at a time" (§14.2) holds by construction**: opening one replaces the other. The palette's second step lives inside `PaletteState`.
- **Pane level**, inside `PaneUi.layers`, topmost first:
  1. `line_filter`
  2. `search_bar`
  3. `block_selection`
- **Tab level:** `magnified` is pane state rather than an overlay, so it survives the palette and drawers opening (🟡 §14.2).

### 7.2 Terminal input modes
| mode | entered when | keys go to | Esc | Ctrl+C / D / Z |
|---|---|---|---|---|
| `Editing` | `A`/`B` mark (prompt is idle) | our editor | (pane layers) | C: clear the editor · D: on an empty editor, send `^D` (exits zsh, like a normal terminal) · Z: ignored |
| `Running` | `C` mark | **raw to the PTY**, encoded per `Term` modes (DECCKM, keypad, kitty flags) | to the PTY when no pane layer is open | written as `0x03`/`0x04`/`0x1A`; the tty driver sends the signals |
| `FullScreen` | alt screen on | raw to the PTY, plus mouse if the app enabled mouse reporting (⇧ bypasses) | **to the app** unless an *app-level* layer is open (§14.1) | as `Running` |
| `Classic` | no integration | raw to the PTY | to the PTY | as `Running` |

- **Paste:** into the editor in `Editing`. In the other modes it goes to the PTY, wrapped in `ESC[200~ … ESC[201~` when the app enabled bracketed paste (mode 2004).
- **⌘ shortcuts never reach the PTY**, in any mode, as in every macOS terminal.
- **⌥ as Meta** in `Running`/`FullScreen`: ✅ `option_as_meta = "left"` by default (left ⌥ sends Meta/ESC-prefix, right ⌥ composes special characters); configurable `left | right | both | none`.
- **The cursor.** In `Editing` the editor draws `❯` and the caret (blinking per §5). In the other modes the grid cursor is drawn.

### 7.3 Routing a key, the single algorithm
```
on_key(k):
  1. if overlay = Some(o):  o.handle(k)?   → done      (Esc: o.back_or_close())
  2. a = keymap.lookup(k, context())        // context = which layers/mode are active
     if a is Some and a.scope allows here:  dispatch(a) → done
  3. pane = focused pane
     for layer in pane.layers (top first):  layer.handle(k)? → done   (Esc closes that layer)
  4. match pane.kind/mode:
       Terminal Editing      → editor.handle(k) (Esc: nothing left → unmagnify, §14.1 step 7)
       Terminal Running/Full → pty.write(encode(k, term.modes))
       Widget/Plugin         → view focus (buttons, table rows), Esc → unmagnify
```
- **Esc follows FEATURES §14.1 exactly.** One layer closes per press, because every step returns `done`.
- The one exception is full screen: in step 3, when the pane is `FullScreen`, Esc skips the pane layers and goes to the app, **except** while the pane's search bar is open: ✅ ⌘F works over a full-screen app (highlights only, the app's cursor never moves), and that search bar takes Esc first.
- **Everything is an `Action`.** Keymap entries, palette rows, rail buttons, pane header buttons, menu items and plugin palette entries are all `Action` values dispatched through one function. The palette is therefore simply the list of registered actions with labels, and keybindings can be configured without extra work.
- **Keymap contexts** follow VS Code/Wave-style `when` clauses: `palette`, `search_bar`, `block_selected`, `editing`, `running`, `fullscreen` and `any`. Defaults come from FEATURES §12, and `[keys]` in config.toml overrides them (§17 Q7).

---

## 8. Tab completion (✅ hybrid)
- **Local completion (tb-editor, instant):**
  - paths, by reading the directory relative to the pane's cwd;
  - command names, from a `$PATH` scan cached and invalidated on `PATH` change;
  - aliases and functions, sent once by the integration after startup as `OSC 6973;names;…`;
  - history entries.
- **zsh completion** applies to an argument position whose command is not path-like. The flow:
  1. The host writes the buffer and cursor to the pane's `cmp` file and sends `ESC [ 6974 ~`.
  2. The `_tb_complete` widget sets `BUFFER`/`CURSOR` and runs `zle complete-word`, with `compadd` wrapped to collect the candidates instead of displaying them. `fzf-tab` uses the same technique, which shows it works inside a live ZLE.
  3. The widget writes the candidates and descriptions to a response file, emits `OSC 6973;cmp;<seq>`, and restores `BUFFER`.
  4. The redraw output falls in the Input phase and is discarded.
- The request is cancelled when the user keeps typing (sequence numbers), with a 300 ms timeout. Local results show immediately and zsh results merge in when they arrive.
- **Cost:** zero processes, about one ms to tens of ms of the shell's own time per request.
- **Phase:** local completion is part of Phase 1; the zsh half is Phase 3.

---

## 9. Rendering and UI (risk 5)
### 9.1 Stack
🟡 Proposed stack:
- `winit` 0.30: window and events.
- `wgpu` 30: the Metal backend on macOS.
- `cosmic-text` 0.19: shaping and font fallback. A curated fallback list is loaded lazily instead of scanning every system font at startup.
- `swash`: rasterization.
- `objc2-app-kit`: vibrancy and the title bar.

### 9.2 Why not a framework
| | idle cost | glass / blur / animation | fights a terminal grid? | text | risk |
|---|---|---|---|---|---|
| **hand-rolled on wgpu** 🟡 | exactly what we write | full control (custom passes) | no, the grid is our own instanced pass | cosmic-text/swash, very good | more UI code to write (lists, text fields, scroll views) |
| iced 0.14 | low (reactive) | custom shaders possible, no blur primitive | view rebuilds on every message; the grid would be a custom widget anyway | cosmic-text | Elm-style rebuilds of a big state |
| egui 0.37 | 0 idle, but **every event re-lays out and re-tessellates the whole UI** | weak | streaming output = a full UI rebuild per frame | ok | fails "render on damage" in spirit |
| gpui 0.2 | low; Zed proves it with alacritty_terminal | window vibrancy yes; **no custom shaders** (pane glass and magnify blur would need tricks) | no (Zed's terminal) | excellent (Core Text) | API churn, a big dependency tree and long compiles; it is Zed's internal framework |
| vello | compute-heavy GPU path | strong | no | good | not lean for a mostly-idle app |

Our UI surface is large but **bounded and known**: headers, rail, palette list, drawers, toasts, a few form controls for the theme editor, and the 13 plugin view nodes. A small retained component tree is enough:
- each component has a cached layout and a cached draw list;
- `Dirty` flags propagate upward;
- our own simple flex layout for `row`/`col` with gaps. `taffy` is kept in reserve in case we outgrow it.

### 9.3 Render passes, per frame and only when damaged
1. **Background.** The gradient/mesh is **evaluated in the fragment shader**: 3 colours plus an angle, with dithering. There is no full-resolution cached texture, which saves about 24 MB at Retina window sizes.
2. **Blurred background for glass.** A dual-Kawase blur at **¼ resolution** (blur is low-frequency, so it looks the same). It is rebuilt only on resize or theme change and takes about 1.5 MB.
3. **Panes:**
   - an SDF rounded-rect quad that samples the blurred background, with tint, opacity and border;
   - then the content: **an instanced cell pass** (one instance per visible glyph, from the atlas), quads for backgrounds, selection and highlights, and chrome text.
4. **Overlays** (palette, drawers): glass over a blurred snapshot of the scene beneath.
5. **Magnify.** During the ~340 ms animation the scene behind is rendered to a ½-resolution texture and blurred live. After that it is **snapshotted**, and the snapshot is refreshed at most 2×/s while the panes underneath change.

### 9.4 Damage and frame pacing
- `ControlFlow::Wait`; nothing runs when idle.
- IO thread → sets `PaneDirty` → a single coalesced `EventLoopProxy` wake → the UI rebuilds the draw lists of dirty panes only → `request_redraw`.
- A redraw draws every pane from its **cached** instance buffers. Metal drawables don't keep earlier contents, so partial presents aren't worth it; replaying cached buffers costs a few thousand quads.
- **Streaming output** (`yes`, `cat` on a big file) is capped at one frame per display refresh. 🟡 `max_fps` (config) defaults to 60, so ProMotion's 120 Hz isn't spent on scrolling text.
- **Cursor blink:** one redraw per 530 ms, only while the window has key focus. ✅ The blink stops after 30 s without input, which brings idle wakeups to zero.
- **Lay out only visible lines.** The scroll position maps to (block, logical line, wrap row) through the per-block height prefix sums (§4.2).

### 9.5 Glyph atlas
- One R8 atlas for monochrome glyphs and one RGBA atlas for colour emoji.
- Both start at 1024² and grow on demand to 4096².
- ASCII uses a fast path (char → glyph, no shaping). Everything else is shaped per run and cached by (text, style).

### 9.6 Measuring
✅ The `gpui` comparison spike is skipped for now (user, 2026-11-28). Phase 0 still records the skeleton's idle RSS, CPU and wakeups as the baseline; §3.1 keeps a later swap possible if the numbers disappoint.

---

## 10. Threads and IO (risk 6)
- **No tokio.** A multi-threaded runtime spawns one thread per core (10 here) and brings in a lot of code. Nothing we do needs async.
- **The IO thread** runs a `polling` (kqueue) loop over:
  - PTY masters (non-blocking);
  - plugin stdout and stderr;
  - child exits via `EVFILT_PROC`;
  - a wake pipe for commands from the UI.
- Per readable PTY, the IO thread reads up to 64 KB, then locks `TermShared`, splits OSC, feeds `Term`, freezes rows and sets dirty flags. Per-pane chunk limits keep a flooding pane from starving the others.
- **Writes:** the UI thread writes to a PTY directly when that wouldn't block. Large pastes go to the IO thread's write queue.
- **Locking.** There is one `Mutex` per pane. The IO thread holds it for at most one 64 KB chunk (well under 1 ms), and the UI thread holds it while copying the visible rows. Frozen blocks are `Arc`'d and immutable, so search never takes the lock.
- **The worker thread** is spawned on the first job and exits after 30 s idle. Jobs carry a cancellation token, and search streams results back incrementally.
- **Timers** (blink, animation, debounce, plugin idle timeouts, widget refresh) live in a min-heap on the UI thread and drive `ControlFlow::WaitUntil`. They need no threads.

---

## 11. Plugin host
### 11.1 Static contributions (no process)
- At startup, and on hot reload, the host scans `~/.config/tblocked/plugins/*/plugin.toml`.
- Palette entries, chips, decoration regexes and block-action `when` rules are registered from the manifests alone. A plugin process starts only when one of them is used (§8.4).

### 11.2 Processes
- Plugins are spawned with `std::process::Command` and piped stdio, each in **its own process group**.
- The IO thread frames stdout into NDJSON lines (max 1 MB per line) and parses them with `serde_path_to_error`, so errors carry exact JSON paths. Messages go to the UI queue.
- Logs are kept in capped ring buffers per plugin: stderr 256 KB, protocol log 512 KB.
- **Lifecycle state machine:**
  ```
  Stopped → Starting (init, wait for hello ≤5s) → Running
  Running ⇄ Paused   (pane hidden: SIGSTOP the group; shown: SIGCONT)
  Paused → Stopped   (hidden > idle_timeout, default 5 min: SIGTERM, SIGKILL after 2s)
  Running → Crashed  (exit) → restart policy with backoff (1s, 2s, 4s… cap 30s)
  ```
  SIGSTOP needs no protocol change and stops CPU use immediately. The pages stay resident, which is why the idle timeout exists.
- **Hot reload:** a change under the plugin's directory, debounced by 300 ms, restarts its running instances in place.

### 11.3 Views
- `render {view}` messages are deserialized into the typed `ViewNode` enum.
- The whole tree is replaced on each message, and only that pane is laid out again.
- Nodes are drawn with the theme's **tones**. Hover on sparklines and bars uses the shared graph-hover component from §6.

### 11.4 Permissions (✅ level decided)
- **Enforced by the host's message handler:**
  - `run` needs `terminal = ["run"]`;
  - `open_url` needs `open_url = true`;
  - `context` messages are only sent if `context = true`.
  
  A denial is logged with the exact manifest fix.
- **Audited by `plugin check`.** During the 15 s soak test the checker:
  - polls the plugin's process group with `libproc` (`proc_listchildpids` and the executable path) and compares it against `exec`;
  - polls socket file descriptors (`proc_pidinfo` with `PROC_PIDFDSOCKETINFO`) for remote hosts and compares them against `net`.
  
  Anything undeclared fails the check, with a fix hint.
- The docs say: **"not a sandbox"**.

### 11.5 CLI
- `tb plugin …` runs the same `tb-plugin` host code **headless**, with no window and no wgpu.
- `check` drives a real handshake, validates every `render` against the schema, and outputs `--json` for agents.

---

## 12. Config, themes, hot reload, session (risk 8)
- **Reading:** `serde` + `toml`, with defaults for everything. Unknown keys produce warnings, not errors.
- **Hot reload.** On a change, debounced by 150 ms, the file is parsed into a new `Arc<Config>`:
  - if the new config is valid, it is swapped in and the theme, keymap and layouts are re-derived;
  - if it is invalid, the **old one stays active** and a toast shows the error with its TOML path.
- **Writing.** The theme editor, "save tab as layout" and layout deletion change `config.toml` through **`toml_edit`**, which keeps the user's comments and ordering. Writes are atomic (temp file + rename), and our own write is ignored by the watcher.
- **Theme derivation.** The 10 inputs become the tokens (dim text, borders, hover, selection, tone colours…) through mixing in OKLCH, with a few dozen lines of our own colour math.
- **Session restore (✅).** Every tab's tree is serialized with **the same code as layout templates**, plus each terminal's cwd. It is saved to `~/Library/Application Support/tblocked/session.toml` on quit and 2 s after any layout change. ✅ At launch, the session wins over `startup_layout`, which is used only when there is no session or `restore_session = false`.

## 13. Widgets and system stats (risk 9)
- `tb-widgets` collectors run on the worker thread, driven by timers that exist **only while their widget is visible**.
- Refreshes are targeted: CPU, memory and network every 1 s; processes every 2 s or slower, using `sysinfo` with a minimal refresh kind.
- Samples are kept in ring buffers of 120 points.
- Each collector produces a `ViewNode`, so built-in widgets and plugin widgets share **one renderer**, the same hover behaviour and the same ⌘F text extraction.

## 14. Search
- **⌘F (pane)** sends a job to the worker thread with `Arc<FrozenLines>` snapshots and a copy of the live screen text. It uses the `regex` crate, or a literal search, with case and scope options.
- Results stream back per block. The visible blocks are searched first, so the count fills in progressively.
- Highlights are drawn for visible lines only.
- §14.4 precedence: lines that have matches skip drawing links and decorations.
- **⌘⇧F (all panes)** runs the same engine over every terminal pane, plus their titles, cwds and commands. It is cancelled when the query changes.
- **Line filter (⌥⌘F)** is a per-block view, `Vec<line index>` plus context, computed on the worker for big blocks.

---

## 15. Resource budget and measurement plan
### 15.1 Proposed targets
These go into the baseline, and they are 🟡 proposals until the Phase 0 numbers exist.
| scenario | target |
|---|---|
| idle, 1 terminal pane, window unfocused | **0.0% CPU, ~0 wakeups/s**, RSS ≤ 80 MB (wgpu/Metal is most of it) |
| idle, focused, cursor blinking | < 0.3% CPU, ≤ 3 wakeups/s (0 once the blink stops) |
| each extra terminal pane | ≤ 3 MB of our own memory (zsh itself is about 3–5 MB extra) |
| `cat` of a 100 MB file | finishes; peak RSS stays within the cap + 20 MB; the UI stays responsive |
| scrollback | ✅ defaults, set in `config.toml` `[limits]` and hot-reloaded: **16 MB of frozen text per pane** (about 200k lines of 80 chars) and **64 MB in total**; evict the oldest whole blocks; a single huge block keeps its first 2k and last 10k lines, with "··· N lines dropped (scrollback cap)" in between |
| magnify | ~41 frames at 120 Hz, then 0 |
| resize drag | < 8 ms per frame, 10k-line blocks visible |

### 15.2 How we measure
- **`scripts/measure.sh <scenario>`:**
  - launches tblocked with `--measure <scenario>`, a built-in driver that opens panes, runs commands and then idles;
  - samples `top -l N -stats pid,cpu,idlew,mem,threads` and the `footprint` (phys_footprint) every second for 60 s;
  - appends one row to `bench/results.md` with the git hash.
- **Internal counters**, behind a debug overlay (⌘⌥⇧D) and `--measure` output: frames rendered, redraw reasons, IO bytes per second, frozen bytes per pane, atlas size, thread count.
- `powermetrics --samplers gpu_power` is used occasionally, since it needs sudo.
- **Every phase ends by re-running the scenarios** and comparing against the Phase 0 baseline. A regression of more than 10% needs an explanation.

---

### 15.3 Phase 0 baseline (measured 2026-11-28)
Release build, Apple M4, macOS 27.0.1, one 980×620 pt window on a Retina display, one zsh pane. The raw table is in `bench/results.md`.

| scenario | measured | target (§15.1) |
|---|---|---|
| idle footprint | **135 MB** (79 MB of it "owned graphics", 29 MB swapchain) | ≤ 80 MB ✗ |
| idle CPU, cursor blinking | 0.4% | < 0.3% ≈ |
| idle CPU, blink stopped | 0.0% | 0.0% ✓ |
| our event-loop wakeups once settled | **0/s** (the ~0.7/s that `top` reports come from AppKit/Metal system threads) | ~0 ✓ |
| threads | 6–7 (main, tb-io, NSEventThread, Metal/dispatch workers) | ~4 of ours ✓ |
| `cat` of 100 MB | 1.3 s including startup, peak 177 MB | responsive, bounded ✓ |
| `seq 1..1,000,000` | 1.3 s, peak 176 MB (10k-line scrollback) | bounded ✓ |
| binary | 7.0 MB, 146 crates in the dependency tree | — |

**Finding: about 78 MB of fixed graphics memory comes from wgpu's presentation path.**
- It is fixed: the same at ¼ and at 2× the window area, after 15 frames or after 430 frames.
- It appears only when frames are presented to the window. Creating the device and pipelines costs 19 MB in total. Twenty offscreen submits cost about 2 MB.
- It does not depend on present mode (Fifo or Immediate), colour space (sRGB or Display P3), memory hints, or what is drawn (the background alone costs the same).
- A minimal native Metal app (Swift, MTKView, same window size, 15 frames) uses **45 MB in total**, with 1.7 MB of graphics memory.
- So this cost is in wgpu's Metal surface path, not in Metal itself or in our scene. The cause is not yet identified.

✅ **Decision (2026-11-28): accept about 135 MB for now** (option 3) and revisit later. Options considered:
1. Keep wgpu and investigate further: find the cause in wgpu-hal's Metal surface code and fix it upstream or work around it.
2. Write a thin direct-Metal `tb-render` for macOS. §3.1 keeps this to one crate; the shaders would be ported from WGSL to MSL. The expected footprint is about 55–60 MB.
3. Accept about 135 MB for now and revisit later.

Smaller wins that are available now:
- `desired_maximum_frame_latency = 1` (2 swapchain images instead of 3) saves about 10 MB at this window size, at the risk of occasional stutter while output streams.

### 15.4 Phase 1 measurements (2026-11-28)
Measured with the screen locked, so the window was occluded and nothing was presented: graphics memory is far below the 15.3 numbers. To compare like with like, the Phase 0 commit was rebuilt and measured under the same conditions.

| scenario | Phase 0 (f567b0d) | Phase 1 | |
|---|---|---|---|
| `cat` of 100 MB, wall incl. startup | 1.12 s, peak 50 MB | 1.40 s, peak 39 MB | +25% time: every byte of output is now kept as text (Phase 0 recycled a 10k-row ring); memory is lower and bounded by the cap |
| `seq 1..1,000,000` | 1.26 s, peak 49 MB | 1.36 s, peak 40 MB | +8% |
| frozen output held after either | n/a | 16–18 MB | the per-pane cap (16 MB) |
| idle, 1 pane (occluded) | 17 MB, 0.0% CPU, 0.10 wakeups/s, 7 threads | 18 MB, 0.0% CPU, 0.07 wakeups/s, 5 threads | +1 MB: loaded history and the shell's names |

Notes:
- Block boundaries first cleared the live grid with `ESC[2J`, which alacritty implements by scrolling the screen into history; its history storage then grows by 1000 rows at once (~3 MB at 120 columns) and keeps them cached. Idle was 21 MB until clearing went through the grid API instead.
- The first Phase 1 build took 9.9 s for the `cat`. Profiling showed every frame counting the wrapped rows of every line, while the IO thread waited on the pane lock. Fixed with an incremental row index per block (a checkpoint every 1024 lines) and a 60 fps frame cap. Freezing then had per-cell overhead; fixed by appending runs of same-styled cells in one copy.
- The scrollback cap (§15.1) is already in Phase 1, in a minimal form with hard-coded limits: without it, Phase 1 would have regressed memory against Phase 0's bounded 10k-row scrollback. Configurable limits arrive with `config.toml` (Phase 2).
- The visible-window numbers (presentation memory, blink CPU) need a re-run with the screen unlocked: `scripts/measure.sh`.

### 15.5 Phase 2 measurements (2026-11-28)
Release build, window visible (screen unlocked), same machine. Phase 1 was rebuilt and measured alongside under the same conditions.

| scenario | Phase 1 (521eaeb) | Phase 2 |
|---|---|---|
| idle footprint, 1 pane | — | 130 MB (79 MB graphics), as Phase 0's 135 MB |
| idle CPU, blinking / settled | — | 0.4% / 0.0% |
| idle wakeups once settled (`top`) | 1.8/s, 5 threads | 1.5–1.9/s, 6 threads (+ `tb-watch`); our event loop itself: 0 |
| `cat` of 100 MB, warm | 1.45 s, peak ~157 MB | 1.45 s, peak ~159 MB |
| `seq 1..1,000,000` | — | 1.36 s, peak 151 MB |
| 1 pane → 4 panes in 2 tabs | — | 130 → 131 MB (+~0.3 MB per pane; each zsh is its own process) |
| magnify | — | ~20 frames at `max_fps` 60, then 0 (the script's 11 undercounts: it starts the animation before the first frame is shown) |

Notes:
- **Config watching was first built on the `notify` crate's FSEvents backend: 2 extra threads and ~3.3 idle wakeups/s.** It was replaced by a 100-line kqueue watcher in `tb-platform` (one thread blocked in `kevent`, no timeout): no measurable idle cost. §2's "FSEvents thread" is now this thread.
- Blur costs nothing unless a drawer or magnify is on screen: then each damaged frame also redraws what is behind at ¼ resolution plus 1–6 small Kawase passes. The two ¼-resolution textures (~1.2 MB at this window size) are created on first use and kept.
- Panes over the window background are **not** blurred: the background is a smooth gradient, so blurring it changes nothing visible. The theme's `blur` value drives the drawer's glass. Real blur of the desktop behind the window (macOS vibrancy) is not done.

### 15.6 Phase 3 measurements (2026-11-28)
Release build, window visible, same machine; the Phase 2 commit (6d8ebfa) was rebuilt and run alternately with Phase 3 for the throughput check.

| scenario | Phase 2 | Phase 3 |
|---|---|---|
| idle footprint, 1 pane | 130 MB (79 MB graphics) | 131 MB (80 MB graphics) |
| idle CPU, blinking / settled | 0.4% / 0.0% | 0.4% / 0.0% |
| idle wakeups once settled (`top`) | 1.5–1.9/s | 0.7/s |
| `cat` of 100 MB, warm, alternating runs | 1.45–1.46 s | 1.45–1.49 s |
| `seq 1..1,000,000` | 1.36 s, peak 151 MB | 1.40 s, peak 155 MB |
| 1 pane → 4 panes in 2 tabs | 130 → 131 MB | 134 → 135 MB |
| magnify | 11 frames | 11 frames |
| search a full pane (16 MB, 207k lines) | — | 2–12 ms on the worker |
| line filter on a 16 MB block | — | 2 ms on the worker |

Notes:
- The first `measure.sh` run showed `cat` at 1.98 s. Alternating the two binaries showed this was the first-run cost of reading the 100 MB file, for either build: there is no regression.
- Thread counts (8 → 10 in the panes scenario) differ by idle macOS dispatch workqueue threads, which the OS adds and removes. tblocked's own threads are unchanged: main, `tb-io`, `tb-watch`, plus `tb-worker` only during a search and up to 30 s after it.
- New memory: per pane, the view state (a few hundred bytes) and, while a search is open, up to 100k matches (16 bytes each). Search jobs share the output (`Arc`), they don't copy it.

## 16. Phasing
✅ Approved by the user 2026-11-28; v1 = the end of Phase 4.
- **Phase 0, skeleton and baseline:**
  - install rustup and set up the workspace, CI-less `cargo test` and the measure script;
  - a winit window with glass background passes 1–2, an atlas and the cell pass;
  - one zsh pane in **Classic** mode through `tb-platform` PTY + `Term`;
  - **record the baseline.**
- **Phase 1, core identity:** *(built on branch `phase-1`, 2026-11-28)*
  - shell bootstrap, OSC splitter, phase machine, frozen blocks with block headers;
  - the editor (macOS editing, undo, history, ghost suggestion, **local completion**);
  - the submit protocol;
  - `Running`/`FullScreen` raw input, the key encoder, paste, mouse in full screen.
- **Phase 2, layout and look:** *(built on branch `phase-2`, 2026-11-28)*
  - tabs, split tree, resize, magnify, rail;
  - keymap + `config.toml` + hot reload;
  - theme derivation, glass, the theme editor drawer;
  - **session restore**.
- **Phase 3, blocks power features:** *(built on branch `phase-3`, 2026-11-28)*
  - sticky headers, folding/auto-fold;
  - search + filters + chip, search all panes, line filter, scrollbar markers;
  - decorations → vim links;
  - **zsh completion**;
  - the scrollback cap and eviction.
- **Phase 4, extensibility:**
  - built-in widgets, the plugin host + protocol v1, the view renderer;
  - the plugin manager pane, the CLI (`new`/`check`/`list`/`schema`/`logs`);
  - the palette (ranked fuzzy, two-step), layout templates + drawer;
  - chips, block actions.

Each phase ends with: the measurement re-run, a short demo to the user, and FEATURES status updates.

---

## 17. Decisions log (2026-11-28)
- ✅ Live grid + frozen blocks (§5).
- ✅ UI on `winit` + `wgpu`, hand-rolled, with rendering decoupled behind `tb-scene` (§3.1). No `gpui` spike for now.
- ✅ Limits in `config.toml` `[limits]`, hot-reloaded: scrollback 16 MB per pane / 64 MB total, fold threshold 300.
- ✅ The `❯` blink stops after 30 s idle.
- ✅ `option_as_meta = "left"`.
- ✅ ⌘F over a full-screen app highlights its visible screen, never moves its cursor; the search bar takes Esc first.
- ✅ The restored session wins over `startup_layout`.
- ✅ ⌘K clears blocks; no slash commands, `clear` goes to the shell.
- ✅ Phasing (§16); v1 = end of Phase 4.

No open architecture questions. New questions that come up during the build get added here.

### Phase 2 build notes (2026-11-28)
- New crates as planned: `tb-layout` (split tree + TOML form) and `tb-config` (schema, presets, derivation, `toml_edit` writer). `tb-app` now holds tabs of `TerminalPane`s (Phase 1's app, per pane) in `terminal.rs`; `actions.rs` is the keymap; `geom.rs` is the `Geometry` that `tb-ui` computes (pane rects, PTY grids, hit regions) and the app uses for focus-by-direction and pointer routing.
- 🟡 Theme derivation mixes colours in sRGB, exactly like the reference demo, rather than in OKLCH as §12 proposed: it matches what was agreed visually and is simpler. Easy to swap later.
- 🟡 The config watcher is our own kqueue thread, not `notify` (§15.5).
- ✅ Window opacity (FEATURES §15.13): render targets hold premultiplied alpha. The background writes `(colour × opacity, opacity)` over a transparent clear, so every straight-alpha draw keeps the target premultiplied. Plain panels now draw their tint over what is behind instead of recomputing the background (same pixels when opaque, cheaper). Backdrop panels replace what is under them in two draws (erase, then add the premultiplied blurred backdrop). Only when opacity < 1 are the window (`set_transparent`) and the Metal layer (`PostMultiplied`) made non-opaque, so an opaque window keeps the compositor's opaque fast path. Cost when used: the window server blends the window over what is behind it on every composite; no extra work in tblocked.
- The scene gained per-layer glass panels and a blur point (`Scene::blur`); `tb-render` draws the background and the layers behind it into ¼-resolution textures and blurs them (§9.3 passes 4–5).
- `--action <name>` drives actions headlessly (e.g. `--action split_right --action magnify`); any measurement flag implies `--no-session`, so measurements never touch the saved session.

### Phase 3 build notes (2026-11-28)
- **Search engine** in `tb-term::search`: one compiled query (`regex-automata`'s meta regex, already in the tree through alacritty, so no new crate) run line by line; matches are reported in display cells. Measured over a full pane (16 MB, 207k lines, release): 2–12 ms per search, 2 ms per line filter.
- **Block output is `Arc<FrozenLines>`** so search jobs can hold it; the row index moved from `RefCell` to an uncontended `Mutex` to make it `Sync`. The IO thread changes output through `Arc::make_mut`, which copies only while a search still holds the old version (the running block, for the length of one job).
- **The worker thread** (`tb-app::worker`) is as planned in §10: started by the first job, gone after 30 s idle, newer jobs cancel older ones for the same target. It runs pane searches, search all panes and line filters. Open searches re-run when a pane's block `generation` changes, and at most every 500 ms while a running block grows.
- **One plan for clicks and drawing.** `tb-ui::list::plan` lays out the visible part of the block list (folds, line filters, "hidden" rows, the pinned header, links, markers) and returns rows plus hit regions; `layout()` keeps the hits and `build()` draws the same plan. A scroll target (`ScrollTarget::Block` / `Line`) set by the app is resolved by the plan and written back in `set_geometry`, so the app never needs row heights.
- **Per-pane view state** (`tb-app::view::PaneUi`): auto-fold, per-block fold/collapse/line filter, selection, search (query, toggles, results, current match), filters, and which field has the keys. Key routing step 3 of §7.3 is `App::pane_layer_key`.
- **zsh completion** as in §8, with two changes: the `compadd` stand-in records `-P`/`-p` prefixes, `-S` suffixes, `-d` descriptions and `IPREFIX` (so `--file=` stays), and the answer may take up to 1 s (the first Tab for a command loads its completion function). A late answer only applies if the buffer and caret are unchanged since Tab. Lesson: in the widget, `builtin typeset -ga x=()` is parsed as a function definition named `builtin`; declare and assign separately.
- **Scrollback cap over all panes** (64 MB): checked when output arrives; the oldest finished block across panes goes first.
- **`--then <action>`** (binary): dispatches actions once the `--run` commands are done and the shell is idle, for snapshots of selection, search and line filters.


### Phase 4 build notes (in progress, branch `phase-4`)
**Slice 1, `tb-plugin` + `tb plugin …` (done, headless, no UI yet):**
- `view.rs` (ViewNode, tones, text extraction for ⌘F, `validate`), `protocol.rs` (HostMsg / PluginMsg, `parse_line`), `manifest.rs` (`plugin.toml`, palette / chip / decoration / block-action sections, validation, scan), `host.rs` (process group spawn, NDJSON framing ≤ 1 MB, permission enforcement for `run` / `open_url` / `context`, SIGSTOP/SIGCONT pause, SIGTERM→SIGKILL stop, 256 KB stderr and 512 KB protocol rings, backoff + restart policy), `check.rs`, `scaffold.rs`, `cli.rs`.
- Errors carry exact JSON paths. serde loses the path inside internally tagged enums, so `view::culprit` finds the bad field by elimination; this is tested (`$.view.children[1].children[0].max`).
- 🟡 Plugin pipes use three parked threads per running plugin (stdout reader that also reaps, stderr reader, stdin writer), **not** tb-io's kqueue loop as §3 planned. Zero cost while idle and far simpler; revisit only if many plugins run at once.
- `check` audits children via `ps` and sockets via `lsof` (no libproc bindings needed). Forks of the plugin's own interpreter are not counted as new programs. Warns above 60 MB RSS or 10 renders/s. Observed idle RSS: bash 2–5 MB, python 15 MB, **node 80 MB**; the scaffold docs say to prefer bash/python for small widgets. The ts scaffold uses `node main.ts` (needs Node ≥ 23.6, no bun).
- `tb plugin logs <name>` runs the plugin headless for N seconds and prints the rings (the app's live log goes in the manager pane's Protocol tab).
- Still to do in Phase 4: built-in widgets (`tb-widgets`), the view renderer in `tb-ui`, widget/plugin pane kinds in `tb-app` + the rail, the plugin manager pane, hot reload, the palette, layout templates + drawer, chips, block actions, decorations from manifests.

**Slice 2, widgets, view renderer, widget and plugin panes, hot reload (done):**
- `tb-widgets`: `Collector` (sysinfo with minimal refresh kinds, 120-point rings) → `ViewNode`; `git_status` parses `git status --porcelain=v1 -b`. Nothing runs by itself: the app calls `sample(kind)` from a timer that exists only for visible kinds.
- `tb-ui/viewdraw.rs`: one renderer for built-in and plugin views (layout while drawing, row = natural widths for text/stat/badge/button and the rest shared). Hover: dashed crosshair + a dot per series + tooltip with "12s ago" or the plugin's x label for sparklines, a value tooltip for bars, row highlight for tables. Hits come back as `Hit::Widget(pane, id)`; tables send `action#row`.
- `tb-app/widgets.rs`: `App.widgets: HashMap<PaneId, WidgetPane>` beside `panes` (terminals). The split tree is untouched; terminal-only code already tolerated unknown ids, and `focused_pane()` falls back to the last focused terminal. Lifecycle: Idle → Starting (hello ≤ 5 s) → Running; hidden → SIGSTOP; hidden 5 min → Stopped; exit → Crashed with backoff per `restart`. Plugin events call the app's `Waker`, so no polling.
- Session and layouts: widget leaves are written as `type = "widget", widget = "cpu"` and `type = "plugin", plugin = "name"`, and restored.
- `tb-platform::watch::TreeWatcher` (kqueue) for plugin hot reload; the app compares directory mtimes to restart only what changed.
- Not yet: the plugin manager pane, the palette, layout templates + drawer, chips, block actions, decorations from manifests, ⌘F inside widget panes.

### 15.7 Phase 4 measurements (slice 2, 2026-11-28, `scripts/measure.sh widgets`)
| scenario | footprint | CPU | idle wakeups |
|---|---|---|---|
| 5 built-in widgets visible (cpu, mem, net, procs, clock) | 133 MB | 1.7% | 0.0/s |
| same 5 in a hidden tab | | 0.4% | 0.1/s |
Baseline for comparison: 131–135 MB idle. The 0.4% is the cursor blink (it stops after 30 s idle).

- Plugin palette entries (slice 3): `tb-app/src/invoke.rs` starts a transient `Instance` per use (no pane), sends `invoke`, routes non-view events through `plugin_effect` (shared with widget panes), and stops it after 10 s; two-step entries use the additive `choices` message (`Event::Choices`) and keep the process up to 30 s. `kind = "command"` is a pane-less plugin.
- Plugin manager (slice 4): `Source::Manager` is a widget pane whose body view is built by `tb-app/src/manager.rs` (list, tabs and state in `WidgetPane.mgr`); `tb-ui/src/manager.rs` draws the list and tab strip around it and adds hit ids `__mgr_sel:` / `__mgr_tab:` / `__mgr_act:` that `widget_click` routes back. Processes and log rings come from the open plugin panes' `Instance`s; memory is a targeted sysinfo refresh of one pid per second while visible.
- Layouts (slice 5): `tb-app/src/layouts.rs` parses `[layouts.*]` into a `tb_layout::Spec` (the session file's tree type) plus metadata, builds panes through `Tree::from_spec`, and edits config.toml through `tb-config` (`with_layout`, `without_layout`, `with_startup_layout`, toml_edit, comments preserved). Per-layout hotkeys become `Action::Layout(i)` in the keymap. UI: `tb-ui/src/layouts.rs` (drawer, thumbnails) and `menu.rs` (`＋ ▾`); naming a saved layout reuses the palette as an input step.
- Chips (slice 6): `tb-plugin/src/chip.rs` runs a chip command (shared with `plugin check`); `tb-app/src/chips.rs` keeps sources (from enabled plugins), a 10 s cache keyed by (plugin, label, cwd) and in-flight set, refreshes from `Polled.prompt`/`cwd_changed` for panes in the active tab, and copies results to `TerminalPane.chips`, which `tb-ui/src/input.rs` draws.
- Block actions (slice 7): block-action plugins are one-shot `Invocation`s (`invoke.rs`) carrying the pane and block; the answer lands in `PaneUi.results`, which `tb-ui/src/list.rs` lays out as `Seg::Result` (rows measured with `viewdraw` and a sizing-only `Tones`) and draws with `viewdraw` above the list layer. Buttons come from `PaneUi.block_actions`, synced by the app when plugins change.
- Decorations (slice 8): rules are compiled once per plugin scan into `PaneUi.decorations` (an `Arc` shared by all panes); `links_in` in `tb-ui/src/list.rs` adds their spans, and `TerminalPane::update_decoration_counts` fills `PaneUi.deco_counts` once per finished block, which `draw_header` shows.
- ⌘F in widget panes (slice 9): `WidgetPane.find` holds the query; `tb-ui/src/widgetfind.rs` lays out the bar above the view; `viewdraw` takes a matcher, highlights matching text runs and returns their offsets (`ViewOut.finds`, copied to `PaneGeom.finds`), which the app uses to scroll to the current match at the next layout.

### 15.7 addendum: end of Phase 4 (2026-11-28, a9e9ec8 + the `--stats` fix, Apple M4, macOS 27.0.1)
Full `scripts/measure.sh` run (rows in `bench/results.md`):

| scenario | footprint | CPU | idle wakeups |
|---|---|---|---|
| idle, 1 pane, cursor blinking | 131 MB (graphics 80 MB) | 0.5% | 2.5/s |
| idle, 1 pane, settled (after 30 s) | | 0.0% | 2.3/s |
| 1 pane → 4 panes (2 tabs), idle | 134 → 135 MB | | |
| cat 100 MB / seq 1..1,000,000 | peak 164 MB | 1.38 s / 1.27 s total | |
| 5 built-in widgets visible | 142 MB | 2.3% | 3.6/s |
| same 5 widgets in a hidden tab | | 0.5% (the cursor blink) | 2.6/s |
| python plugin widget, visible | 131 MB (plugin process 5 MB) | 0.7% + 0.0% plugin | |
| python plugin widget, hidden (SIGSTOP) | 131 MB (plugin 5 MB) | 0.5% + 0.0% plugin | |
| plugin manager pane visible | 131 MB | 0.6% | 3.5/s |

Reading: the idle baseline is unchanged from Phase 0 (131–135 MB). Five visible widgets cost about 11 MB and 2% CPU (slightly more than the 1.7% of slice 2: the processes table now lists up to 120 rows and a pid column); hidden, they cost nothing beyond the blink. A python plugin is 5 MB of its own and rounds to 0% CPU at one render a second; hiding its pane stops it. The manager pane adds nothing measurable. An earlier `measure.sh` hang was our bug, not the screen: in Phase 4 `print_stats` (used by `--stats`, which the `idle` scenario passes) locked the pane's session twice in one expression, and the mutex is not reentrant. Fixed; `measure.sh` also had a bash 3.2 empty-array error in the new `plugin` scenario, fixed.

What was measured without a window:
- Search over a full pane (16 MB, 207k lines): 12.1 ms lazy, 1.8 ms for a literal; unchanged from Phase 3.
- A python widget plugin (`tb plugin check`, 4 s soak): peak 15 MB RSS, 1.2 renders/s.
- Costs added in this phase that run only on events: chips (a short process at a prompt in a new directory, at most every 10 s per directory, active tab only), decoration counts (once per finished block, ≤ 50,000 lines), palette invocations and block actions (a process per use, stopped after ≤ 10 s). Nothing added runs on a timer while idle, apart from the manager pane's 1 s refresh while it is visible and the existing visible-widget sampling.


---

## 18. Inline images (FEATURES §20) ✅ approved 2026-12-06

Nothing in the stack draws pixels today. `alacritty_terminal` parses no image protocol, `tb-scene` has no image primitive and `tb-render` has no texture pipeline. The pieces below add that, in the same shape as the OSC marks (§5.2).

### 18.1 Parsing (IO thread, `tb-term`)
- **The splitter learns two more sequences:** `ESC _ G … ESC \` (kitty APC) and `ESC ] 1337 ; File= … BEL` (iTerm2). Both are cut out before `Term`, like OSC 7/133.
- **Large payloads get a streaming state**, because an inline iTerm2 image is one sequence of several MB. Once inside an image sequence, the splitter appends only the new bytes and scans them for the terminator, so nothing is rescanned. Every `read()` today rescans the held-back tail, which would be O(n²) here.
- **Size limit:** encoded payloads are capped at 2 × the pool cap. Anything bigger is dropped, with an error reply for kitty.
- **Kitty, version 1:**
  - **Actions:** `a=t` (transmit), `T` (transmit and display), `p` (place), `q` (query), `d` (delete: `a/A`, `i/I`, `p/P`, `c/C`; other targets are ignored).
  - **Formats:** `f=24/32/100` (raw RGB, raw RGBA, PNG), plus `o=z` (zlib compression).
  - **Transfer:** `t=d` (chunked `m=1`), `t=f` (file), `t=t` (temp file, deleted after reading, only inside a temp directory) and `t=s` (POSIX shared memory).
  - **Placement keys:** `c/r` (cells), `C=1` (don't move the cursor), `q=1/2` (quiet). We also read `i/I/p` ids and the `x/y/w/h` source rectangle.
  - **Replies** (`ESC _ G i=…;OK ESC \` or an error code) go back through the existing `take_replies` path, so `kitten icat` and others detect support by querying.
  - **Not in version 1:** animation (`a=f/a/c`, answered with an error), Unicode placeholders (`U=1`, used by tmux and neovim), and the `z`/`X`/`Y` offsets (ignored).
- **iTerm2 version 1:** `File=` with `inline=1`, `name`, and `width/height` as `N`, `Npx`, `N%` or `auto`. `MultipartFile` and `FilePart` are also accepted. `inline=0` (a file download) is ignored.
- **Decoding:**
  - The IO thread reads only the **header** (width and height), which takes microseconds, so the placement can happen in stream order.
  - The full decode runs on one small **decode thread**, which starts on the first image and exits after 30 s idle. That way a large PNG never stalls the other panes' output. Until the pixels are ready, the image area stays blank.
  - Formats: PNG and JPEG (and kitty's raw formats). GIF is left for later (first frame only, when we add it).
  - **New dependencies:** `png` (which brings in `fdeflate`/`miniz_oxide`, also used for `o=z`) and `zune-jpeg`. Both are pure Rust and small. I'd avoid the `image` crate: it's heavier and we'd use about 5% of it.

### 18.2 Placing images in the grid: marker cells
- **The idea:** an image occupies the cells it covers, as in kitty. When an image is placed at the cursor, `tb-term` feeds `Term` one **marker cell per covered row** at the image's column:
  - `U+10FFFD` on the first row and `U+10FFFC` on the others (Private Use Area, plane 16);
  - with a 24-bit foreground colour that encodes the placement id;
  - with `\n` between rows, so the screen scrolls naturally;
  - then the cursor moves past the image, unless `C=1` was given.
- **Why this works:** everything that already exists keeps working with no special cases:
  - the rows scroll, wrap, get frozen (`drain_history` keeps them because the rows aren't blank), get cut by the scrollback cap and get cleared by ⌘K;
  - auto-fold counts them as the rows the image covers, as §20.4 asks;
  - full-screen apps (w3m, yazi) get the same treatment on the alternate screen, and their images vanish when the cells are overwritten or the screen is left (§20.8).
- **What else uses the markers:**
  - `freeze_row` records `ImageRef { line, col, placement }` for anchor cells in `FrozenLines.images`, a small vector, empty for nearly all blocks.
  - Drawing skips the marker glyphs and draws the image at the anchor.
  - Copying text and search strip the markers (§20.9).
- **Size in cells:** `cols = ceil(px_w / cell_w)` and `rows = ceil(px_h / cell_h)`, measured in physical pixels, with one image pixel per screen pixel as in kitty. If the image is wider than the grid it is scaled to fit when placed. A later resize scales it down to the new width and leaves blank rows below (§20.5); the program isn't asked to resend.

### 18.3 The image pool (`tb-term`, shared by all panes)
- **Structure:** `Arc<Mutex<ImagePool>>`, written by the IO and decode threads and read by the UI. Each image has an id, a name, its pixel size, its source (`File(path)`, `Inline` or `Shm`), `pixels: Option<Arc<[u8]>>` (RGBA), `last_used`, an optional `thumb` and a `generation` counter. The pool also holds the placements: id → (image, cols, rows).
- **Cap:** decoded pixels count against `[images] pool_mb` (default **32**, hot-reloaded). When an insert or a lower cap goes over it, the least recently used pixels are freed. The UI sets `last_used` when it draws an image.
  - A freed image keeps its metadata and **thumbnail**. The thumbnail (96 px tall, about 37 KB) is made just before the pixels are dropped, or when a folded block first shows it. That way we don't pay for thumbnails of images that are never folded or freed.
- **Lifetime:**
  - When a block is dropped (by the scrollback cap, ⌘K or `clear`), its `FrozenLines.images` release their placements.
  - An image with no placements left is deleted outright, metadata included. A kitty `a=t` image that never gets a placement lives only until it's evicted.
  - Leaving the alternate screen releases its placements.
  - So the pool's metadata stays bounded by the scrollback.
- **Reload:** an image from `File(path)` can be decoded again on request (reload, ⌘C, the viewer). Inline and shared-memory images can't.

### 18.4 Drawing (`tb-scene`, `tb-render`, `tb-ui`)
- **`tb-scene`** gets `Layer.images: Vec<ImageQuad { rect, image: ImageRef(Arc pixels, id, generation), alpha }>`, drawn after quads and before glyphs, inside the layer's clip. It's still pure, with no GPU types.
- **`tb-render`** gets one new pipeline: a textured quad, linear filtering, one bind group per texture.
  - **Texture cache** keyed by (id, generation). **Textures not drawn in a frame are destroyed after that frame**, so GPU memory equals what is on screen (§20.2).
  - Scrolling an image back in costs one re-upload, about 1–3 ms for 8 MB.
  - Cheaper later if needed: upload a copy shrunk to its displayed size (a 1920×1080 image shown 800 px wide becomes 1.4 MB instead of 8.3 MB), at the cost of a CPU resize when the size changes.
- **`tb-ui` (block list and full-screen grid):**
  - Marker glyphs are skipped, and an `ImageQuad` is emitted for each anchor in view.
  - A freed image draws as a one-line stub: `▨ freed image · fjord.jpg · 1920×1080 · 7.9 MB · reload` (reload only for file sources). Its remaining marker rows collapse: each block keeps a short `collapsed: Vec<(line, rows)>` correction that the row index applies at lookup time, and an eviction bumps a pool generation so the visible blocks lay out again.
  - The fold row of a folded block shows the images' thumbnails.

### 18.5 App (`tb-app`, `tb-platform`)
- **Viewer layer** (a pane layer in §7.1, like the search bar):
  - opened by double-click on an image, or **⌘Y** (`view_image`) on the selected block;
  - ← → step through the block's images; Esc closes;
  - draws the full image fit to the window over a dimmed backdrop, using the same texture path, with no extra RAM.
  - Double-click is new to `tb-app`: a click count with a 400 ms window on the existing mouse-down path.
- **⌘C on a selected block with an image** copies the first image as PNG:
  - macOS: NSPasteboard `public.png` through `objc2-app-kit`, which is already a dependency (`pbcopy` can't carry images).
  - Linux: `wl-copy -t image/png`, or `xclip -t image/png`.
  - PNG encoding uses the `png` crate (fast compression). `src/png.rs` can then be retired.
  - A freed image from a file is decoded again first; an inline one falls back to copying the text, with a toast.
- **Config:** `[images] pool_mb = 32` and `enabled = true` (off = sequences are dropped, kitty queries get an error, so programs fall back to text).

### 18.6 Costs
- **No images:** one more byte compared per `ESC` in the splitter, and the empty `images` vectors. No threads, no textures. Effectively zero.
- **With images:** RAM up to the pool cap (32 MB) plus thumbnails and metadata (about 40 KB per freed image, bounded by the scrollback). GPU: only the images on screen. CPU: one header parse inline, one decode per image on the decode thread, and one upload whenever an image scrolls into view.
- **Binary size:** about +300 KB for `png` and `zune-jpeg` (to be measured).

### 18.7 Slices
1. **`tb-term`:** splitter states, kitty and iTerm2 parsing, replies, pool, markers, `FrozenLines.images`, lifetime. Unit tests feed recorded `kitten icat` and `imgcat` byte streams; the zsh end-to-end test gets one `icat`-style case.
2. **`tb-scene` and `tb-render`:** `ImageQuad`, the texture pipeline and cache. `--snapshot` of `--run "kitten icat …"` as a visual check.
3. **`tb-ui`:** images in blocks and full-screen apps, scale to fit, stub and collapse, fold thumbnails.
4. **`tb-app`:** the viewer and ⌘Y, double-click, ⌘C as PNG, reload, `[images]` config, palette entries.
5. **Measurements:** RSS and graphics memory with 0, 1 and 10 images, plus the pool cap behaviour, added to §15 and `scripts/measure.sh images`.

### 18.8 Build notes (branch `inline-images`, 2026-12-06)
All five slices are built as §18.1–18.7 describe, with these differences and details:
- **The viewer is an app overlay** (`Overlay::Image`, like the palette), not a pane layer: it covers the workspace, so one overlay at a time fits better than a per-pane layer.
  - Keys: ← → step through the block's images. Esc or Space closes. `1`/`0` or a click on the image toggles fit / 1:1. A click outside closes it.
  - Fit allows up to 2× on Retina, so a small image isn't tiny.
- **Images wider than the pane are stored at the pane's width in pixels** (downscaled once, when decoded). This saves RAM and GPU memory for big photos: a 4K image would otherwise take 33 MB, more than the whole pool. The cost: the viewer's 1:1 shows the stored size, and widening the pane later doesn't sharpen the image.
- **⌘Y falls back:** on the selected block, else the pinned block, else the last block with an image. The palette has "View image in current block".
- **Copy uses the block's "copy" action and ⌘C on a selected block** (both are `CopyOutput`). It copies the first image as PNG, through `osascript` on macOS or `wl-copy`/`xclip` on Linux. A freed image from a file is decoded again for the copy; a freed inline image falls back to copying the text, with a toast that says why.
- **`--stats`** gains `images`, `image_pool_bytes`, `image_thumb_bytes` and `image_texture_bytes`.
- **Deleting a kitty placement erases its marker cells** from the screen, so frozen output never refers to a deleted placement. Kitty deletes (`a=d`) only touch placements not yet frozen into a block: a later program can't remove images from earlier blocks.
- **Placement ids are 24-bit and are reused after 16 M placements.** In theory a very old frozen marker could then point at a newer image; we accept that.
- **Not built:** the source rectangle (`x/y/w/h`), animation, Unicode placeholders, GIF. Kitty answers `ENOTSUP` for the unsupported actions.

### 18.9 Measurements (2026-12-06, `scripts/measure.sh images`, Apple M4, release)
| | footprint | graphics | pool |
|---|---|---|---|
| 0 images | 125 MB | 80 MB | — |
| 1 image 1920×1080 (stored at the 1960 px pane width) | 139 MB | 87 MB | 6.8 MB decoded, 6.8 MB texture |
| 10 images 1920×1080 | 170 MB | 88 MB | 4 kept (27.1 MB), 6 freed to stubs with thumbnails; 7.4 MB textures (only what's on screen) |

- **The pool cap and "GPU = what's visible" hold.** With 10 images there are about 10 MB of footprint the pool and textures don't account for. Most likely these are transfer and decode buffers (the base64 text plus the encoded PNG, briefly) that the allocator keeps rather than handing back. Worth a look if images become frequent.
- **No images:** the only cost is the splitter's check for `ESC _`. No thread, no texture, no allocation.

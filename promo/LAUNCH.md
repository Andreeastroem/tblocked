# Launch drafts

Every number is from `bench/results.md` (Apple M4, macOS 27). Rules: say "terminal emulator", never "open source", no competitor numbers. Post only after a full release (not a pre-release) exists and the site is live.

Site: https://andreeastroem.github.io/tblocked/ · Repo: https://github.com/Andreeastroem/tblocked

## Show HN
**Title:** Show HN: tblocked – a native, block-based terminal emulator for macOS (source-available)

Hi HN. tblocked is a terminal emulator I wrote in Rust. Every command and its output is a block (exit status, duration, cwd; failures get a red edge), but it's your real zsh over a PTY, with OSC 133 marks finding the blocks. The input never intercepts what you type, there are no slash commands, and no account.

Other things it does: panes with magnify and a rail of widgets (CPU, memory, network, processes, git), glass themes with a live theme drawer, and plugins: a folder with a `plugin.toml` and any program that speaks newline-delimited JSON on stdin/stdout. `tb plugin new/check/schema` exist so a coding agent can scaffold and validate a plugin on its own. There is no AI in the terminal itself.

I cared about cost: it renders only on damage, so it sits at 0.0% CPU when settled (~2.3 wakeups/s, the cursor blink). `seq 1 1000000` takes 1.3 s with a 164 MB peak, and search across 207k lines takes 2–12 ms. Idle memory is about 131 MB, of which ~80 MB is the GPU presentation surface, so lean and bounded, not tiny. Numbers and method are in bench/.

Caveats: macOS on Apple Silicon only, not notarized for now (Open Anyway in System Settings), zsh only. The license is PolyForm Noncommercial: source-available and free for personal use, not open source.

The demo videos on the site are recordings of the real app running a sample project. Feedback welcome, especially from people who live in zsh.

## r/rust
**Title:** tblocked: a block-based terminal emulator in Rust (wgpu/Metal, plugins over NDJSON)

Built a terminal emulator in Rust. Highlights for this sub: render-on-damage with wgpu on Metal (0.0% CPU settled), OSC 133 shell integration over a PTY, bounded scrollback per pane, and a plugin host where plugins are separate processes speaking NDJSON on stdio (so a plugin crash can't take the emulator down; hidden-tab plugins are SIGSTOPped). Measurements are in bench/results.md. macOS only, source-available (PolyForm Noncommercial), not open source. Repo + videos: https://github.com/Andreeastroem/tblocked

## r/commandline
**Title:** A terminal emulator where every command is a block, but it's still plain zsh

tblocked keeps your normal zsh (no slash commands, nothing intercepts input) and uses OSC 133 marks to group each command + output into a block: exit status, duration, cwd, fold, filter lines, re-run, copy. Plus panes, a widget rail, glass themes. No AI, no account. macOS / Apple Silicon, not notarized for now, free for personal use (source-available). https://github.com/Andreeastroem/tblocked

## Short thread (X / Mastodon)
1. I built a terminal emulator out of blocks. Native Rust, macOS. Every command is a block with exit status, duration and cwd. Failures get a red edge. [hero.mp4]
2. It's still your real zsh. No slash commands, no account, no AI. OSC 133 marks find the blocks. [blocks.mp4]
3. Lean on purpose: 0.0% CPU when settled, 1M lines of `seq` in 1.3 s, search across 207k lines in 2–12 ms. ~131 MB idle (80 MB of it GPU surface). [speed.mp4]
4. Panes, magnify, a rail of widgets, glass themes with a live drawer. [panes.mp4] [glass.mp4]
5. Plugins are a folder + any program speaking JSON on stdio. `tb plugin new/check/schema` so an agent can write one. [plugins.mp4]
6. macOS, Apple Silicon, not notarized for now. Source-available, free for personal use. https://andreeastroem.github.io/tblocked/

## Before posting
- Cut a full release tag so the Download button works.
- Re-watch each video end to end.
- Keep the comparison table out unless Wave has a clean idle measurement.

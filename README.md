# tblocked

**A terminal emulator made of blocks.** Native Rust for macOS. Every command is a block; glass themes, real panes and widgets, and plugins an agent can write in one sitting. No AI, no account, no Electron.

[![tblocked running a failing test as a block](site/media/card.png)](https://andreeastroem.github.io/tblocked/)

<p align="center"><img src="site/media/hero.gif" alt="tblocked: blocks pile up, a failing test, a split pane, the theme drawer" width="720"></p>

**[Website](https://andreeastroem.github.io/tblocked/) · [Download](https://github.com/Andreeastroem/tblocked/releases/latest)** (macOS, Apple Silicon)

The command is `tb`.

## Why

- **Blocks, without the baggage.** Each command and its output is one block with exit status, duration, cwd and line count; failures get a red edge. It is your real zsh over a PTY (OSC 133 marks find the blocks), so the input never intercepts what you type.
- **Lean.** Renders only on damage: 0.0% CPU when settled, about 2.3 wakeups/s (the cursor blink). `seq 1 1000000` in 1.3 s at a 164 MB peak; search across 207,000 lines in 2–12 ms. Idle memory is about 131 MB, roughly 80 MB of it the GPU presentation surface. Measured on an Apple M4, macOS 27: [bench/results.md](bench/results.md).
- **Panes and widgets.** Splits, magnify, a rail of CPU / memory / network / process / git / clock widgets, layout templates.
- **Glass you can theme.** Ten values make a theme; live theme drawer, five presets, hot-reloaded `config.toml`.
- **Plugins an agent can write.** A folder with `plugin.toml` and any program that speaks newline-delimited JSON on stdin/stdout. `tb plugin new | check | schema` let an agent scaffold, validate and fix one without a human.

## Install

1. Download the zip from [Releases](https://github.com/Andreeastroem/tblocked/releases/latest), unzip, and move `tblocked.app` to Applications.
2. Early builds are not notarized, so macOS blocks the first launch ("Apple could not verify…"). Either run `xattr -dr com.apple.quarantine /Applications/tblocked.app` once and open the app normally, or try to open it, click **Done**, then go to System Settings → Privacy & Security, scroll to **Security** and click **Open Anyway** (shown for about an hour after the blocked attempt).
3. Plugins need whatever they are written in; macOS ships `python3` only with the Xcode command-line tools.

From source: `cargo run --release`, or `scripts/bundle.sh --open` for a `.app`.

## Not for you if

You need Linux or Windows (macOS only for now), want AI built into your terminal emulator (there is none, by design), or need a signed, notarized installer today.

## Docs

[FEATURES.md](FEATURES.md) (the spec) · [ARCHITECTURE.md](ARCHITECTURE.md) · [bench/](bench/)

## License

Source-available under [PolyForm Noncommercial 1.0.0](LICENSE): free for personal use. It is not OSI-approved open source.

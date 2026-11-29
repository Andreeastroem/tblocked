## tblocked v0.1.1

A terminal emulator made of blocks. Native Rust for macOS (Apple Silicon).

**Fixes since v0.1.0:** the v0.1.0 zip was reported by macOS as "damaged and can't be opened"; the app bundle is now properly signed (ad-hoc). If you downloaded v0.1.0, please use this one.

**Install:** unzip `tblocked-v0.1.1-arm64.zip` and move `tblocked.app` to Applications. This build is **not notarized**, so macOS blocks the first launch ("Apple could not verify…"). Run `xattr -dr com.apple.quarantine /Applications/tblocked.app` once and open it normally, or try to open it, click **Done**, then System Settings → Privacy & Security → scroll to **Security** → **Open Anyway** (shown for about an hour after the blocked attempt). The command is `tb`.

**What's in it**
- Blocks: each command and its output is a block with exit status, duration, cwd and line count; failures get a red edge; fold, filter, re-run, copy; sticky headers and search (⌘F).
- Panes and widgets: splits, magnify, a rail of CPU / memory / network / process / git / clock widgets, layouts, command palette (⌘⇧P), session restore.
- Glass themes: live theme drawer (⌘,), five presets, hot-reloaded `config.toml`.
- Plugins: a folder with `plugin.toml` plus any program speaking NDJSON on stdio; `tb plugin new | check | list | schema | logs`; widgets, palette commands, chips, block actions, decorations; hot reload.

**Measured** (Apple M4, macOS 27; see `bench/results.md`): 0.0% CPU when settled, ~131 MB resident at idle, `seq 1 1000000` in 1.3 s, search across 207k lines in 2–12 ms.

**Know before you install:** macOS on Apple Silicon only; zsh only; plugins need whatever runtime they're written in (`python3` ships with macOS only via the Xcode command-line tools); no AI features, by design.

**License:** source-available under PolyForm Noncommercial 1.0.0, free for personal use. Not OSI open source.

Site: https://andreeastroem.github.io/tblocked/

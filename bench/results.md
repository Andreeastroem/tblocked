# Resource measurements

Appended by `scripts/measure.sh`. Compare each phase against the Phase 0 baseline (ARCHITECTURE §15).

### 2026-11-28 · 882c9f8 · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| idle, 1 pane, blinking (5–25 s) | 135 MB (graphics 79 MB) | 0.4% | 0.9/s | 6 |
| idle, 1 pane, settled (35–65 s) | | 0.0% | 0.7/s | |
| cat 100 MB file (wall incl. startup) | peak 177 MB | 1.29s total | | |
| seq 1..1,000,000 (10k-line scrollback) | peak 176 MB | 1.33s total | | |

Notes on the Phase 0 baseline:
- Of the 135 MB, about 78 MB is a fixed graphics allocation from wgpu's Metal presentation path. A native Metal app with the same window uses 45 MB in total. Details and options: ARCHITECTURE §15.3.
- Our own event loop wakes 0 times per second once the cursor stops blinking. The ~0.7/s idle wakeups that `top` reports come from AppKit and Metal system threads.

### 2026-11-28 · Phase 1 (branch phase-1, uncommitted) vs Phase 0 (f567b0d) · Apple M4 · macOS 27.0.1 · screen locked

Both builds measured back to back under the same conditions. The screen was locked, so the window was occluded and no frames were presented: graphics memory is far below a visible window's (compare rows within this table only, not with the 135 MB above).

| scenario | Phase 0 | Phase 1 |
|---|---|---|
| idle, 1 pane: footprint | 17 MB (malloc small 9 MB) | 18 MB (malloc small 10 MB) |
| idle, 1 pane: CPU / wakeups (30 s) | 0.0% / 0.10/s | 0.0% / 0.07/s |
| threads | 7 | 5 |
| cat 100 MB file (wall incl. startup) | 1.12 s, peak 50 MB | 1.40 s, peak 39 MB |
| seq 1..1,000,000 | 1.26 s, peak 49 MB | 1.35 s, peak 40 MB |

Notes:
- `cat` is +25%: Phase 1 keeps every byte of output as frozen text (bounded by the 16 MB per-pane cap), where Phase 0 recycled a 10k-row ring. Peak memory is lower.
- Three regressions were found and fixed while measuring: per-frame row counting over every line (first build: 9.9 s for the `cat`), per-cell freezing overhead, and `ESC[2J` at block boundaries making alacritty allocate a ~3 MB history cache (idle was 21 MB before that fix).
- Still to do with the screen unlocked: the visible-window idle numbers (presentation memory, blink CPU).

### 2026-11-28 · 521eaeb+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| idle, 1 pane, blinking (5–25 s) | 130 MB (graphics 79 MB) | 0.4% | 2.8/s | 8 |
| idle, 1 pane, settled (35–65 s) | | 0.0% | 3.8/s | |
| cat 100 MB file (wall incl. startup) | peak 150 MB | 1.66s total | | |
| seq 1..1,000,000 (blocks, 16 MB cap) | peak 151 MB | 1.37s total | | |
| 1 pane → 4 panes (2 tabs), idle | 130 MB → 131 MB | | | 8 |
| magnify animation (frames, max_fps 60) | | 12 frames | | |

### 2026-11-28 · 521eaeb+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| idle, 1 pane, blinking (5–25 s) | 130 MB (graphics 79 MB) | 0.4% | 1.6/s | 8 |
| idle, 1 pane, settled (35–65 s) | | 0.0% | 1.5/s | |
| cat 100 MB file (wall incl. startup) | peak 159 MB | 1.45s total | | |
| seq 1..1,000,000 (blocks, 16 MB cap) | peak 151 MB | 1.36s total | | |
| 1 pane → 4 panes (2 tabs), idle | 130 MB → 131 MB | | | 8 |
| magnify animation (frames, max_fps 60) | | 11 frames | | |

### 2026-11-28 · 6d8ebfa+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| idle, 1 pane, blinking (5–25 s) | 131 MB (graphics 80 MB) | 0.4% | 0.1/s | 8 |
| idle, 1 pane, settled (35–65 s) | | 0.0% | 0.7/s | |
| cat 100 MB file (wall incl. startup) | peak 164 MB | 1.98s total | | |
| seq 1..1,000,000 (blocks, 16 MB cap) | peak 155 MB | 1.40s total | | |
| 1 pane → 4 panes (2 tabs), idle | 134 MB → 135 MB | | | 10 |
| magnify animation (frames, max_fps 60) | | 11 frames | | |

### 2026-11-28 · 6d8ebfa+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| cat 100 MB file (wall incl. startup) | peak 163 MB | 1.72s total | | |

### 2026-11-28 · 6d8ebfa+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| cat 100 MB file (wall incl. startup) | peak 155 MB | 1.45s total | | |

Notes (Phase 3):
- The `cat` rows above vary between 1.45 and 1.98 s between runs; the slow ones are each binary's first run, before the 100 MB file is cached. Alternating runs with the Phase 2 build (6d8ebfa): 1.45–1.46 s vs 1.45–1.49 s.
- 10 threads vs 8: idle macOS dispatch workqueue threads; tblocked's own threads are unchanged.
- Search over a full pane (16 MB, 207k lines): 2–12 ms on the worker thread; line filter 2 ms (`cargo test --release -p tb-app timing -- --ignored --nocapture`).

### 2026-11-28 · 72e46e8+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| 5 built-in widgets visible (6–26 s) | 133 MB | 1.7% | 0.0/s | |
| same 5 widgets in a hidden tab | | 0.4% | 0.1/s | |

### 2026-11-28 · 72e46e8+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| 5 built-in widgets visible (6–26 s) | 51 MB | 1.5% | 4.2/s | |
| same 5 widgets in a hidden tab | | 0.0% | 3.5/s | |

### 2026-11-28 · a9e9ec8+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| python plugin widget, visible | 141 MB (plugin 5 MB) | 0.7% + 0.0% plugin | | |
| python plugin widget, hidden | 131 MB (plugin 5 MB) | 0.5% + 0.0% plugin | | |

### 2026-11-28 · a9e9ec8+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| plugin manager pane visible (6–26 s) | 131 MB | 0.6% | 3.5/s | |

### 2026-11-28 · a9e9ec8+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| idle, 1 pane, blinking (5–25 s) | 131 MB (graphics 80 MB) | 0.5% | 2.5/s | 8 |
| idle, 1 pane, settled (35–65 s) | | 0.0% | 2.3/s | |
| cat 100 MB file (wall incl. startup) | peak 164 MB | 1.38s total | | |
| seq 1..1,000,000 (blocks, 16 MB cap) | peak 164 MB | 1.27s total | | |
| 1 pane → 4 panes (2 tabs), idle | 134 MB → 135 MB | | | 9 |
| magnify animation (frames, max_fps 60) | | 11 frames | | |
| 5 built-in widgets visible (6–26 s) | 142 MB | 2.3% | 3.6/s | |
| same 5 widgets in a hidden tab | | 0.5% | 2.6/s | |
| python plugin widget, visible | 131 MB (plugin 5 MB) | 0.7% + 0.0% plugin | | |
| python plugin widget, hidden | 131 MB (plugin 5 MB) | 0.5% + 0.0% plugin | | |
| plugin manager pane visible (6–26 s) | 131 MB | 0.6% | 3.5/s | |

### 2026-12-06 · e29c696+dirty · Apple M4 · macOS 27.0.1

| scenario | footprint | CPU | idle wakeups | threads |
|---|---|---|---|---|
| 0 images 1920×1080 (0 in pool: 0.0 MB decoded, 0.0 MB textures) | 125 MB (graphics 80 MB) | | | |
| 1 images 1920×1080 (1 in pool: 6.8 MB decoded, 6.8 MB textures) | 139 MB (graphics 87 MB) | | | |
| 10 images 1920×1080 (10 in pool: 27.1 MB decoded, 7.4 MB textures) | 170 MB (graphics 88 MB) | | | |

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

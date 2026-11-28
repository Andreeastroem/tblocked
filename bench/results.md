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

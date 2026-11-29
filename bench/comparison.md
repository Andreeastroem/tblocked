# Comparison with other terminals (informal)

Measured with `scripts/measure-app.sh <App.app> [secs]`: summed `phys_footprint` (Activity
Monitor "Memory") and summed `top` CPU over all processes in the bundle, 20–30 s window.
Apple M4, macOS 27.0.1, 2026-11-29. **Not controlled benchmarks**: different feature sets,
different window contents. Use as ballpark, and say so wherever quoted.

| terminal | state when measured | processes | footprint | CPU |
|---|---|---|---|---|
| tblocked | 1 pane, idle (bench/results.md) | 1 | 131 MB (graphics 80 MB) | 0.0 % settled, 0.5 % blinking |
| Warp (stable) | fresh launch, 1 restored tab, logged in, idle | 2 | 354–368 MB | 1.1 % |
| Wave | the user's own running session, several tabs, in use | 6 | 838 MB | 10.4 % |

Caveats
- **Wave is not an idle baseline.** It was measured read-only in the user's live session. Wave
  holds a single-instance lock, so a clean second copy cannot be launched without quitting it.
  To get a fair number: quit Wave, relaunch it with one empty tab, wait 60 s, run the script.
- Warp's footprint includes its restored session text; an empty tab would be a little lower.
- Warp was launched for the measurement and quit afterwards.
- Do **not** publish relative claims ("3× lighter") from this table until Wave has a clean run.

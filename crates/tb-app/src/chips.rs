//! Context chips from plugins (FEATURES §8.4): a short command from a plugin's manifest,
//! run in a pane's directory when it gets a prompt in a new directory (and again at a prompt
//! once the answer is 10 s old); its first output line is the chip, shown above the input.
//! No plugin process is involved. Only panes in the active tab are refreshed, and at most
//! one run per chip and directory is in flight.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tb_layout::PaneId;

use crate::App;

/// A cached answer is reused for this long.
pub const CHIP_TTL: Duration = Duration::from_secs(10);
const CACHE_MAX: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub struct ChipSource {
    pub plugin: String,
    pub dir: PathBuf,
    pub label: String,
    pub command: Vec<String>,
}

pub type ChipKey = (String, String, PathBuf);

impl App {
    /// Rebuild the chip sources from the installed (and enabled) plugins.
    pub(crate) fn rebuild_chip_sources(&mut self, plugins: &[tb_plugin::manifest::Plugin]) {
        self.chip_sources = plugins
            .iter()
            .flat_map(|p| {
                p.manifest.chip.iter().map(|c| ChipSource {
                    plugin: p.manifest.name.clone(),
                    dir: p.dir.clone(),
                    label: c.label.clone(),
                    command: c.command.clone(),
                })
            })
            .collect();
        self.chip_cache.clear();
        self.apply_chips();
    }

    /// Start the runs a pane needs (new directory, or a stale answer). Only for panes in
    /// the active tab.
    pub(crate) fn refresh_chips(&mut self, pane: PaneId) {
        if self.chip_sources.is_empty() || !self.tab().tree.contains(pane) {
            return;
        }
        let Some(cwd) = self.panes.get(&pane).and_then(|p| p.cwd.clone()) else { return };
        let now = Instant::now();
        for s in self.chip_sources.clone() {
            let key: ChipKey = (s.plugin.clone(), s.label.clone(), cwd.clone());
            let fresh = self.chip_cache.get(&key).is_some_and(|(_, at)| now.duration_since(*at) < CHIP_TTL);
            if fresh || !self.chip_busy.insert(key.clone()) {
                continue;
            }
            let (tx, wake, cwd) = (self.chip_tx.clone(), self.wake.clone(), cwd.clone());
            std::thread::spawn(move || {
                let text = tb_plugin::chip::run_chip(&s.command, &s.dir, &cwd);
                let _ = tx.send((key, text));
                wake();
            });
        }
    }

    /// Collect finished runs. True if a visible chip changed.
    pub(crate) fn drain_chips(&mut self) -> bool {
        let mut any = false;
        while let Ok((key, text)) = self.chip_rx.try_recv() {
            self.chip_busy.remove(&key);
            if self.chip_cache.len() >= CACHE_MAX {
                self.chip_cache.clear();
            }
            self.chip_cache.insert(key, (text, Instant::now()));
            any = true;
        }
        any && self.apply_chips()
    }

    /// Put the cached chips on every pane. True if any pane's chips changed.
    fn apply_chips(&mut self) -> bool {
        let mut changed = false;
        let sources = self.chip_sources.clone();
        let cache = &self.chip_cache;
        for p in self.panes.values_mut() {
            let chips: Vec<(String, String)> = match &p.cwd {
                Some(cwd) => sources
                    .iter()
                    .filter_map(|s| {
                        let (text, _) = cache.get(&(s.plugin.clone(), s.label.clone(), cwd.clone()))?;
                        Some((s.label.clone(), text.clone()?))
                    })
                    .collect(),
                None => Vec::new(),
            };
            if p.chips != chips {
                p.chips = chips;
                changed = true;
            }
        }
        changed
    }
}

//! Plugin palette entries (FEATURES §8, §9; ARCHITECTURE §11): the plugin's process starts
//! only when one of its entries is used, gets `invoke {action}` after the handshake, and is
//! stopped shortly after. An entry whose label ends in "…" is asked for `choices` first;
//! the picked value goes back as `invoke {action, arg}` on the same process.

use std::time::{Duration, Instant};

use tb_layout::PaneId;
use tb_plugin::host::{Event, Instance};
use tb_plugin::protocol::{BlockInfo, HostMsg, PaneSize, Target, ThemeInfo};

use crate::palette::{Item, Then};
use crate::{App, Overlay};

/// A process started for a palette entry waits this long for its `hello`.
const HELLO_WITHIN: Duration = Duration::from_secs(5);
/// After the final `invoke` the process may take this long to act, then it is stopped.
const ACT_WITHIN: Duration = Duration::from_secs(10);
/// A two-step entry waits this long for the user to pick (and the plugin to answer).
const CHOOSE_WITHIN: Duration = Duration::from_secs(30);

pub struct Invocation {
    pub id: u64,
    plugin: String,
    entry: String,
    inst: Instance,
    hello: bool,
    started: Instant,
    stop_at: Instant,
    /// A block action: the pane and block it answers for, and what the plugin is shown.
    block: Option<(PaneId, u64, BlockInfo)>,
}

impl App {
    /// Start `plugin`'s process for palette entry `entry`. `two_step`: it will be asked for
    /// choices. Returns the invocation id.
    pub(crate) fn start_invocation(&mut self, plugin: &str, entry: &str, two_step: bool) -> Option<u64> {
        let Some(p) = self.palette_plugins.iter().find(|p| p.manifest.name == plugin).cloned() else {
            self.toast(format!("{plugin}: plugin not found (removed since the palette opened?)"), true);
            return None;
        };
        let init = HostMsg::Init {
            protocol: 1,
            pane: PaneSize { cols: 60, rows: 20 },
            theme: ThemeInfo { dark: !self.tokens.light },
            config: serde_json::to_value(&p.manifest.config).unwrap_or_default(),
        };
        match Instance::spawn_notify(&p, &init, Some(self.wake.clone())) {
            Ok(inst) => {
                self.inv_seq += 1;
                let now = Instant::now();
                self.invocations.push(Invocation {
                    id: self.inv_seq,
                    plugin: plugin.into(),
                    entry: entry.into(),
                    inst,
                    hello: false,
                    started: now,
                    stop_at: now + if two_step { CHOOSE_WITHIN } else { HELLO_WITHIN + ACT_WITHIN },
                    block: None,
                });
                Some(self.inv_seq)
            }
            Err(e) => {
                self.toast(format!("{plugin}: cannot start `{}`: {e}", p.manifest.command.join(" ")), true);
                None
            }
        }
    }

    /// A plugin's block action was clicked: start its process and hand it the block.
    pub(crate) fn run_block_plugin(&mut self, pane: PaneId, block: u64, idx: usize) -> bool {
        let Some(p) = self.block_plugins.get(idx).cloned() else { return false };
        let Some(def) = p.manifest.block_action.clone() else { return false };
        let info = {
            let Some(pp) = self.panes.get(&pane) else { return false };
            let t = pp.term();
            let Some(b) = t.session.blocks.iter().find(|b| b.id == block) else { return false };
            let mut output = b.out.plain_text();
            if output.len() > 256 * 1024 {
                let mut cut = 256 * 1024;
                while !output.is_char_boundary(cut) {
                    cut -= 1;
                }
                output.truncate(cut);
            }
            BlockInfo { command: b.command.clone(), output, exit: b.exit }
        };
        let init = HostMsg::Init {
            protocol: 1,
            pane: PaneSize { cols: 60, rows: 20 },
            theme: ThemeInfo { dark: !self.tokens.light },
            config: serde_json::to_value(&p.manifest.config).unwrap_or_default(),
        };
        let name = p.manifest.name.clone();
        match Instance::spawn_notify(&p, &init, Some(self.wake.clone())) {
            Ok(inst) => {
                self.inv_seq += 1;
                let now = Instant::now();
                self.invocations.push(Invocation {
                    id: self.inv_seq,
                    plugin: name.clone(),
                    entry: def.label.clone(),
                    inst,
                    hello: false,
                    started: now,
                    stop_at: now + HELLO_WITHIN + ACT_WITHIN,
                    block: Some((pane, block, info)),
                });
                if let Some(pp) = self.panes.get_mut(&pane) {
                    pp.ui.results.insert(
                        block,
                        crate::view::BlockResult {
                            plugin: name,
                            label: def.label,
                            view: tb_plugin::ViewNode::Text {
                                value: "running…".into(),
                                tone: Some(tb_plugin::Tone::Dim),
                                size: None,
                            },
                        },
                    );
                }
            }
            Err(e) => self.toast(format!("{name}: cannot start `{}`: {e}", p.manifest.command.join(" ")), true),
        }
        true
    }

    /// The user picked a choice: send it to the process that offered it.
    pub(crate) fn invoke_with(&mut self, inv: u64, value: String) {
        let Some(i) = self.invocations.iter_mut().find(|i| i.id == inv) else {
            self.toast("the plugin stopped before you picked: try the entry again".into(), true);
            return;
        };
        i.inst.send(&HostMsg::Invoke { action: i.entry.clone(), block: None, arg: Some(value) });
        i.stop_at = Instant::now() + ACT_WITHIN;
    }

    pub(crate) fn stop_invocation(&mut self, inv: u64) {
        if let Some(at) = self.invocations.iter().position(|i| i.id == inv) {
            self.invocations.remove(at).inst.stop();
        }
    }

    pub(crate) fn invocations_deadline(&self) -> Option<Instant> {
        self.invocations.iter().map(|i| if i.hello { i.stop_at } else { i.stop_at.min(i.started + HELLO_WITHIN) }).min()
    }

    /// Handle what the invoked processes said. True if a redraw is due.
    pub(crate) fn drive_invocations(&mut self, now: Instant) -> bool {
        if self.invocations.is_empty() {
            return false;
        }
        let mut redraw = false;
        let mut live = Vec::new();
        for mut inv in std::mem::take(&mut self.invocations) {
            let mut done = false;
            let events: Vec<Event> = inv.inst.events.try_iter().collect();
            for ev in events {
                match ev {
                    Event::Hello => {
                        inv.hello = true;
                        let block = inv.block.as_ref().map(|(_, _, info)| info.clone());
                        inv.inst.send(&HostMsg::Invoke { action: inv.entry.clone(), block, arg: None });
                    }
                    // A block action's answer goes under its block; the process is done.
                    Event::Render { view, target: Target::Block } => {
                        if let Some((pane, block, _)) = inv.block.clone()
                            && let Some(p) = self.panes.get_mut(&pane)
                        {
                            p.ui.results.insert(
                                block,
                                crate::view::BlockResult { plugin: inv.plugin.clone(), label: inv.entry.clone(), view },
                            );
                            redraw = true;
                        }
                        done = true;
                    }
                    Event::Choices(items) => {
                        let items: Vec<Item> = items
                            .into_iter()
                            .map(|c| Item {
                                grp: String::new(),
                                src: inv.plugin.clone(),
                                hint: c.hint.unwrap_or_default(),
                                key: String::new(),
                                then: Then::PluginArg {
                                    inv: inv.id,
                                    value: c.value.unwrap_or_else(|| c.label.clone()),
                                },
                                label: c.label,
                            })
                            .collect();
                        if let Some(Overlay::Palette(p)) = &mut self.overlay
                            && let Some(st) = p.stage.as_mut().filter(|s| s.inv == Some(inv.id))
                        {
                            st.note = items.is_empty().then(|| format!("{} offered no choices", inv.plugin));
                            st.items = items;
                            redraw = true;
                        }
                    }
                    Event::Exited { .. } => done = true,
                    Event::Render { .. } => {}
                    ev => redraw |= self.plugin_effect(&inv.plugin, ev),
                }
            }
            let late = !inv.hello && now >= inv.started + HELLO_WITHIN;
            if late {
                self.toast(format!("{}: no hello within 5 s: the palette entry did nothing", inv.plugin), true);
            }
            if (late || now >= inv.stop_at || done)
                && let Some((pane, block, _)) = &inv.block
                && let Some(p) = self.panes.get_mut(pane)
                && p.ui.results.get(block).is_some_and(|r| r.plugin == inv.plugin && r.view.text().trim() == "running…")
            {
                p.ui.results.insert(
                    *block,
                    crate::view::BlockResult {
                        plugin: inv.plugin.clone(),
                        label: inv.entry.clone(),
                        view: tb_plugin::ViewNode::Text {
                            value: format!("{} did not answer", inv.plugin),
                            tone: Some(tb_plugin::Tone::Warn),
                            size: None,
                        },
                    },
                );
            }
            if done || late || now >= inv.stop_at {
                if let Some(Overlay::Palette(p)) = &mut self.overlay
                    && let Some(st) = p.stage.as_mut().filter(|s| s.inv == Some(inv.id) && s.items.is_empty())
                {
                    st.note = Some(format!("{} did not answer", inv.plugin));
                }
                inv.inst.stop();
                redraw = true;
            } else {
                live.push(inv);
            }
        }
        self.invocations = live;
        redraw
    }
}

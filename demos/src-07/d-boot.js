/* =================================================================== 07: adapt demo 03's plugin host to the block model */
addPluginActions = function () { /* 07 renders plugin block actions from the block model (renderBlock) */ };
invokeBlockAction = function (def, b) {
  if (!def?.enabled) return toast("plugin disabled");
  const p = [...panes.values()].find(x => x.blocks?.includes(b)); if (!p) return;
  const inst = spawn(def, null, view => { b.plug = { name: def.name, label: def.blockAction.label, view }; renderPane(p, { keep: true }); });
  setTimeout(() => hostSend(inst, { type: "invoke", action: def.blockAction.id, block: { command: b.cmd, output: b.lines.join("\n"), exit: b.exit } }), 250);
};
// plugin panes: status dot in the header (§14.5) + keep ⌘F highlights after re-renders (§14.3)
const _renderInst = renderInst;
renderInst = function (inst) {
  _renderInst(inst);
  const p = inst.pane; if (!p || p.inst !== inst) return;
  const dot = p.el.querySelector(".hdot"); if (dot) dot.className = "hdot " + ({ running: "running", starting: "running", crashed: "crashed" }[inst.state] || "");
  const pv = p.body.querySelector(".pview"); if (pv) pv.dataset.spec = "§8.2 plugin view nodes";
  if (p.find?.open) applyFind(p);
};
const _renderManager = renderManager;
renderManager = function (p, full) { _renderManager(p, full); const mg = p.body.querySelector(".mgr"); if (mg) mg.dataset.spec = "§8.5 plugin manager"; if (p.find?.open && (full || p.mgr.tab === "protocol")) applyFind(p); };
const _redrawWidgets = redrawWidgets;
redrawWidgets = function () { _redrawWidgets(); if (activeTab) leaves(activeTab.root).forEach(p => p.kind === "widget" && p.find?.open && applyFind(p)); };
// switching tabs: hidden panes had no size, so recompute gutter + sticky
const _activate = activate;
activate = function (tab) { _activate(tab); requestAnimationFrame(() => leaves(tab.root).forEach(p => p.kind === "term" && (updateGutter(p), updateSticky(p)))); };
addEventListener("resize", () => activeTab && leaves(activeTab.root).forEach(p => p.kind === "term" && updateGutter(p)));
// new terminal panes render their (empty) list right away
const _createTermPane = createTermPane;
createTermPane = function (cwd, opts) { const p = _createTermPane(cwd, opts); renderPane(p); return p; };

/* =================================================================== boot */
renderPluginRail();
applyTheme();
const t1 = createTermPane("~/code/tblocked"); seedHistory(t1);
newTab({ kind: "split", dir: "row", sizes: [1.6, 1], children: [
  leaf(t1),
  { kind: "split", dir: "col", sizes: [1.15, 1.25, .7], children: [leaf(createPluginPane("docker")), leaf(createPluginPane("weather")), leaf(createPluginPane("flaky"))] },
] });
newTab({ kind: "split", dir: "row", sizes: [1.6, 1], children: [
  leaf(createManagerPane("docker", "protocol")),
  { kind: "split", dir: "col", sizes: [1.2, 1], children: [leaf(createPluginPane("gh-prs")), leaf(createPluginPane("battery"))] },
] });
newTab({ kind: "split", dir: "row", sizes: [1.4, 1], children: [
  leaf(createTermPane("~")),
  { kind: "split", dir: "col", sizes: [1, 1, 1], children: [leaf(createWidgetPane("cpu")), leaf(createWidgetPane("mem")), leaf(createWidgetPane("net"))] },
] });
activate(tabs[0]); focusPane(t1);
renderPane(t1, { bottom: true });
setInterval(tickSim, 1000);
setInterval(() => refreshManagers(false), 1000);
setTimeout(() => toast("Integrated demo · <b>⌥P</b> palette · <b>§</b> in the rail labels each part with its FEATURES.md section · <b>?</b> keys", 6000), 500);

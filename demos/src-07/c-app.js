/* =================================================================== layers (§14.1 Esc, §14.2 one at a time) */
// App-level layers are mutually exclusive: opening one closes the other. Esc closes only the topmost.
let openLayer = null;
const LAYER = {
  palette:  { show: () => { $("#palWrap").classList.add("show"); palStage = null; $("#palQ").value = ""; palSel = 0; renderPal(); $("#palQ").focus(); }, hide: () => { palStage = null; $("#palWrap").classList.remove("show"); } },
  gsearch:  { show: () => { $("#gsWrap").classList.add("show"); const i = $("#gq"); i.value = G.q || (activeTab?.focused?.S?.q ?? ""); G.q = i.value; i.focus(); i.select(); renderGlobal(); }, hide: () => $("#gsWrap").classList.remove("show") },
  plusmenu: { show: () => { renderPlus(); $("#plusMenu").classList.add("show"); }, hide: () => $("#plusMenu").classList.remove("show") },
  panemenu: { show: () => $("#paneMenu").classList.add("show"), hide: () => $("#paneMenu").classList.remove("show") },
  theme:    { show: () => $("#drawer").classList.add("show"), hide: () => $("#drawer").classList.remove("show") },
  layouts:  { show: () => { renderLayouts(); $("#ldrawer").classList.add("show"); }, hide: () => { $("#ldrawer").classList.remove("show"); $("#savebox").classList.remove("show"); } },
  keys:     { show: () => $("#keys").classList.add("show"), hide: () => $("#keys").classList.remove("show") },
};
function showLayer(n) { if (openLayer === n) return; if (openLayer) hideLayer(openLayer, false); openLayer = n; LAYER[n].show(); syncRail(); }
function hideLayer(n, refocus = true) {
  LAYER[n].hide(); if (openLayer === n) openLayer = null; syncRail();
  if (refocus && activeTab?.focused) focusPane(activeTab.focused);
}
const toggleLayer = n => openLayer === n ? hideLayer(n) : showLayer(n);
function syncRail() {
  $("#themeBtn").classList.toggle("on", openLayer === "theme");
  $("#layoutsBtn").classList.toggle("on", openLayer === "layouts");
  $("#specBtn").classList.toggle("on", document.body.classList.contains("spec"));
}
$("#themeBtn").onclick = () => toggleLayer("theme");
$("#dclose").onclick = () => hideLayer("theme");
$("#layoutsBtn").onclick = () => toggleLayer("layouts");
$("#lclose").onclick = () => hideLayer("layouts");
$("#keysBtn").onclick = () => toggleLayer("keys");
$("#keys").addEventListener("mousedown", e => { if (e.target.id === "keys") hideLayer("keys"); });
$("#palBtn").onclick = () => toggleLayer("palette");
$("#palWrap").addEventListener("mousedown", e => { if (e.target.id === "palWrap") hideLayer("palette"); });
$("#gsWrap").addEventListener("mousedown", e => { if (e.target.id === "gsWrap") hideLayer("gsearch"); });
$("#plusBtn").onclick = e => { e.stopPropagation(); toggleLayer("plusmenu"); };
// clicks outside a menu close it (but don't steal focus from what was clicked)
document.addEventListener("mousedown", e => {
  if ((openLayer === "plusmenu" && !e.target.closest("#plusMenu, #plusBtn")) || (openLayer === "panemenu" && !e.target.closest("#paneMenu, [data-a=more]"))) hideLayer(openLayer, false);
});
function toggleSpec() {
  const on = document.body.classList.toggle("spec"); syncRail();
  toast(on ? "Spec labels <b>on</b> — each dashed region names its section in FEATURES.md" : "Spec labels off");
}
$("#specBtn").onclick = toggleSpec;

/* Esc: exactly one thing per press (§14.1) */
function onEscape(e) {
  const stop = () => { e.preventDefault(); e.stopImmediatePropagation(); };
  if (openLayer) { stop(); if (openLayer === "palette" && palStage) palBack(); else hideLayer(openLayer); return; }
  const p = activeTab?.focused; if (!p) return;
  if (p.alt) return;                                   // full-screen app gets Esc
  if (p.kind === "term") {
    const lfb = p.blocks.find(b => b.lf);
    if (lfb) { stop(); lfb.lf = null; renderPane(p, { keep: true }); p.ta.focus(); return; }
    if (p.S.open) { stop(); closeFind(p); return; }
    if (p.selected) { stop(); selectBlock(p, null); return; }
  } else if (p.find?.open) { stop(); closePaneFind(p); return; }
  if (mag) { stop(); unmagnify(); }
}

/* =================================================================== navigation helpers (from demo 03) */
function focusDir(dx, dy) {
  if (mag) unmagnify(true);
  const cur = activeTab.focused.el.getBoundingClientRect(); let best = null, bs = Infinity;
  for (const p of leaves(activeTab.root)) {
    if (p === activeTab.focused) continue;
    const r = p.el.getBoundingClientRect();
    const gap = dx > 0 ? r.left - cur.right : dx < 0 ? cur.left - r.right : dy > 0 ? r.top - cur.bottom : cur.top - r.bottom;
    if (gap < -2) continue;
    const ov = dx ? Math.min(cur.bottom, r.bottom) - Math.max(cur.top, r.top) : Math.min(cur.right, r.right) - Math.max(cur.left, r.left);
    const score = gap + (ov > 0 ? -ov * .001 : 10000 - ov);
    if (score < bs) { bs = score; best = p; }
  }
  if (best) focusPane(best);
}
function focusNum(n) { const l = leaves(activeTab.root); if (l[n - 1]) { if (mag && mag !== l[n - 1]) unmagnify(true); focusPane(l[n - 1]); } }
const autoDir = p => p.el.clientWidth > p.el.clientHeight * 1.6 ? "row" : "col";
function splitFocused(dir) { const f = activeTab.focused; splitPane(activeTab, f, dir || autoDir(f), createTermPane(f.cwd || lastTerm?.cwd || "~")); }
function openFromRail(w, plugin) {
  const f = activeTab.focused;
  const np = plugin ? createPluginPane(plugin) : w === "term" ? createTermPane(lastTerm?.cwd || "~") : w === "manager" ? createManagerPane() : createWidgetPane(w);
  splitPane(activeTab, f, autoDir(f), np);
  return np;
}
$("#rail").addEventListener("click", e => { const b = e.target.closest("button"); if (b?.dataset.w || b?.dataset.plugin) openFromRail(b.dataset.w, b.dataset.plugin); });

/* pane ⋯ overflow menu (§14.5) — shows the header buttons hidden at narrow widths */
function openPaneMenu(p, btn) {
  const r = btn.getBoundingClientRect(), m = $("#paneMenu");
  const items = [
    p.kind === "term" && ["fold", `Auto-fold: ${p.autoFold ? "on → off" : "off → on"}`, "⇧⌘."],
    ["find", "Search this pane", "⌘F"], ["gfind", "Search all terminal panes", "⌘⇧F"],
    ["right", "Split right", "⌘D"], ["down", "Split down", "⌘⇧D"], ["mag", mag === p ? "Restore" : "Magnify", "⌘⇧↩"], ["close", "Close pane", "⌘W"],
  ].filter(Boolean);
  m.innerHTML = `<div class="mhd"><span>pane ${leaves(activeTab.root).indexOf(p) + 1}</span><button class="sclose" data-pm="x">✕</button></div>` + items.map(([k, l, key]) => `<div class="mi" data-pm="${k}"><span>${l}</span><span class="k">${key}</span></div>`).join("");
  m.style.left = Math.min(r.left - 180, innerWidth - 270) + "px"; m.style.top = (r.bottom + 4) + "px";
  m.onclick = ev => {
    const k = ev.target.closest("[data-pm]")?.dataset.pm; if (!k) return; hideLayer("panemenu", false);
    ({ fold: () => toggleAutoFold(p), find: () => paneFind(p), gfind: () => showLayer("gsearch"), right: () => { focusPane(p); splitFocused("row"); },
       down: () => { focusPane(p); splitFocused("col"); }, mag: () => magnify(p), close: () => closePane(p), x: () => {} })[k]();
  };
  showLayer("panemenu");
}

/* =================================================================== global keys (capture phase) */
const ARROWS = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
document.addEventListener("keydown", e => {
  if (e.key === "Escape") return onEscape(e);
  const k = e.code, meta = e.metaKey, alt = e.altKey, ctrl = e.ctrlKey, sh = e.shiftKey;
  const optOnly = alt && !meta && !ctrl;                      // demo stand-in for ⌘ combos the browser steals
  const p = activeTab?.focused, inFind = document.activeElement?.closest?.(".find");
  const go = fn => { e.preventDefault(); e.stopImmediatePropagation(); fn(); };
  // app level — always available, also over overlays and full-screen apps
  if ((meta && sh && k === "KeyP") || (optOnly && k === "KeyP")) return go(() => toggleLayer("palette"));
  if ((meta && k === "Comma") || (optOnly && k === "Comma")) return go(() => toggleLayer("theme"));
  if (optOnly && k === "KeyL" && !(inFind && p?.kind === "term")) return go(() => toggleLayer("layouts"));
  if (optOnly && k === "KeyS") return go(toggleSpec);
  if (meta && sh && !alt && k === "KeyF") return go(() => toggleLayer("gsearch"));
  if (openLayer === "palette" || openLayer === "gsearch") return;   // the overlay's input owns the rest
  if (meta && alt && /^Digit[1-9]$/.test(k)) { const t = Object.entries(TEMPLATES).find(([, x]) => x.key === "⌘⌥" + k.slice(5)); if (t) return go(() => openLayout(t[0])); }
  if (((meta && !alt) || optOnly) && !sh && /^Digit[1-9]$/.test(k)) { const t = tabs[+k.slice(5) - 1]; if (t) return go(() => activate(t)); }
  if (meta && !sh && !alt && (k === "BracketLeft" || k === "BracketRight")) return go(() => cycleTab(k === "BracketLeft" ? -1 : 1));
  if (ctrl && sh && ARROWS[k]) return go(() => focusDir(...ARROWS[k]));
  if (ctrl && sh && /^Digit[1-9]$/.test(k)) return go(() => focusNum(+k.slice(5)));
  if ((meta && !alt && k === "KeyT") || (optOnly && k === "KeyT")) return go(() => newTab());
  if (!p) return;
  if ((meta && !alt && k === "KeyW") || (optOnly && k === "KeyW")) return go(() => closePane(p));
  if ((meta && !alt && k === "KeyN") || (optOnly && k === "KeyN")) return go(() => splitFocused());
  if ((meta && !alt && !sh && k === "KeyM") || (optOnly && k === "KeyM") || (meta && sh && k === "Enter")) return go(() => magnify(p));
  if (meta && !alt && k === "KeyD") return go(() => splitFocused(sh ? "col" : "row"));
  if (p.alt) return;                                          // keys below belong to the pane's content; full-screen apps get them instead
  if (meta && alt && k === "KeyF") return go(() => p.kind === "term" && lineFilter(p, currentBlock(p, 20)));
  if (meta && !sh && k === "KeyF") return go(() => paneFind(p));
  if (meta && k === "KeyG") return go(() => p.kind === "term" ? (p.S.open || openFind(p), gotoMatch(p, p.S.cur + (sh ? -1 : 1))) : (p.find?.open || openPaneFind(p), stepPaneFind(p, sh ? -1 : 1)));
  if (p.kind !== "term") return;
  if (meta && k === "Period") return go(() => sh ? toggleAutoFold(p) : foldCurrent(p));
  if (meta && k === "KeyK") return go(() => { p.blocks = []; p.selected = null; renderPane(p); toast("blocks cleared"); });
  if (meta && (e.key === "ArrowUp" || e.key === "ArrowDown")) return go(() => {
    const vis = p.blocks.filter(b => isVisibleB(p, b)); if (!vis.length) return;
    const i = vis.findIndex(b => b.id === p.selected);
    const j = e.key === "ArrowUp" ? (i < 0 ? vis.length - 1 : Math.max(0, i - 1)) : (i < 0 ? 0 : Math.min(vis.length - 1, i + 1));
    selectBlock(p, vis[j].id, true);
  });
  if (inFind && optOnly && ["KeyC", "KeyR", "KeyL"].includes(k)) return go(() => toggleSearchOpt(p, { KeyC: "cas", KeyR: "regex", KeyL: "only" }[k]));
}, true);

/* =================================================================== search all panes (⌘⇧F) — terminal panes only (§14.3) */
const G = { q: "", cas: false, regex: false, items: [], on: 0 };
function renderGlobal() {
  const re = buildRegex(G.q, G.cas, G.regex), res = $("#gres"); G.items = [];
  if (!re) { res.innerHTML = `<div class="gs-more" style="padding:10px 14px">${re === undefined ? '<span class="err">invalid regex</span>' : "type to search every terminal pane — blocks, commands, titles and directories"}</div>`; $("#gcount").textContent = ""; return; }
  const mark = t => { re.lastIndex = 0; let out = "", last = 0, m, n = 0; while ((m = re.exec(t)) && n < 50) { if (!m[0]) { re.lastIndex++; continue; } out += esc(t.slice(last, m.index)) + `<mark>${esc(m[0])}</mark>`; last = m.index + m[0].length; n++; } return { html: out + esc(t.slice(last)), n }; };
  let html = "", total = 0, paneHits = 0;
  for (const tab of tabs) for (const p of leaves(tab.root)) {
    if (p.kind !== "term") continue;
    const title = p.customTitle || "zsh", hits = []; let count = 0;
    const meta = mark(`${title} ${p.cwd}`).n;
    p.blocks.forEach(b => {
      const c = mark(b.cmd); if (c.n) { count += c.n; hits.push({ b, line: -1, html: c.html }); }
      b.lines.forEach((l, i) => { const r = mark(l); if (r.n) { count += r.n; hits.push({ b, line: i, html: r.html }); } });
    });
    if (!count && !meta) continue;
    paneHits++; total += count;
    G.items.push({ tab, p }); const pi = G.items.length - 1;
    html += `<div class="gs-pane" data-k="${pi}"><span class="pn">${esc(tab.label.textContent)} · ${leaves(tab.root).indexOf(p) + 1}</span><span>${mark(title).html}</span><span class="meta">${mark(p.cwd).html}</span>${p === activeTab.focused ? '<span class="here">this pane</span>' : ""}<span class="cnt">${count ? count + " match" + (count > 1 ? "es" : "") : "name/cwd match"}</span></div>`;
    hits.slice(0, 4).forEach(h => { G.items.push({ tab, p, h }); html += `<div class="gs-line" data-k="${G.items.length - 1}"><span class="c">${esc(h.b.cmd)}</span><span class="t">${h.html}</span></div>`; });
    if (hits.length > 4) html += `<div class="gs-more">+${hits.length - 4} more lines in this pane</div>`;
  }
  res.innerHTML = html || `<div class="gs-more" style="padding:10px 14px">no matches in any terminal pane</div>`;
  $("#gcount").innerHTML = total || paneHits ? `<b>${total}</b> matches in ${paneHits} pane${paneHits > 1 ? "s" : ""}` : "";
  G.on = clamp(G.on, 0, Math.max(0, G.items.length - 1)); markGlobal();
}
function markGlobal() { $("#gres").querySelectorAll(".on").forEach(x => x.classList.remove("on")); const el = $("#gres").querySelector(`[data-k="${G.on}"]`); if (el) { el.classList.add("on"); el.scrollIntoView({ block: "nearest" }); } }
function chooseGlobal(k) {
  const it = G.items[k]; if (!it) return;
  hideLayer("gsearch", false);
  if (activeTab !== it.tab) activate(it.tab);
  focusPane(it.p);
  const p = it.p; Object.assign(p.S, { q: G.q, cas: G.cas, regex: G.regex });
  openFind(p);
  if (it.h) { const g = p.S.matches.findIndex(m => m.b === it.h.b.id && m.line === it.h.line); gotoMatch(p, Math.max(0, g)); }
}
let gT;
$("#gq").addEventListener("input", e => { G.q = e.target.value; G.on = 0; clearTimeout(gT); gT = setTimeout(renderGlobal, 80); });
$("#gq").addEventListener("keydown", e => {
  if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); G.on = clamp(G.on + (e.key === "ArrowDown" ? 1 : -1), 0, G.items.length - 1); markGlobal(); }
  if (e.key === "Enter") { e.preventDefault(); chooseGlobal(G.on); }
});
$("#gres").addEventListener("click", e => { const k = e.target.closest("[data-k]")?.dataset.k; if (k != null) chooseGlobal(+k); });
$("#gCase").onclick = () => { G.cas = !G.cas; $("#gCase").classList.toggle("on", G.cas); renderGlobal(); };
$("#gRegex").onclick = () => { G.regex = !G.regex; $("#gRegex").classList.toggle("on", G.regex); renderGlobal(); };

/* =================================================================== layout templates (§10) */
const T_ = (title, run, cwd) => ({ type: "terminal", ...(title && { title }), ...(run && { run }), ...(cwd && { cwd }) });
const TEMPLATES = {
  dev: { desc: "shell + live checker + PRs", cwd: "inherit", key: "⌘⌥1",
    root: { split: "row", sizes: [2, 1], panes: [T_("shell"), { split: "col", sizes: [1, 1], panes: [T_("check", "cargo watch -x check"), { type: "plugin", plugin: "gh-prs" }] }] } },
  monitor: { desc: "system widgets, 2×2", cwd: "~", key: "⌘⌥2",
    root: { split: "row", sizes: [1, 1], panes: [{ split: "col", sizes: [1, 1], panes: [{ type: "widget", widget: "cpu" }, { type: "widget", widget: "mem" }] },
      { split: "col", sizes: [1, 1], panes: [{ type: "widget", widget: "net" }, { type: "widget", widget: "procs" }] }] } },
  "api-debug": { desc: "logs + db + shell for the API", cwd: "~/code/api", key: "⌘⌥3",
    root: { split: "col", sizes: [1, 1.4], panes: [{ split: "row", sizes: [1.3, 1], panes: [T_("logs", "docker logs -f api"), T_("db", "psql orders_dev")] }, T_("shell")] } },
  web: { desc: "dev server, shell, docker, clock", cwd: "~/code/web",
    root: { split: "row", sizes: [1.2, 1.2, .8], panes: [T_("server", "npm run dev"), T_("shell"), { split: "col", sizes: [1.4, 1], panes: [{ type: "plugin", plugin: "docker" }, { type: "widget", widget: "clock" }] }] } },
  plugins: { desc: "plugin manager + PRs + battery", cwd: "inherit",
    root: { split: "row", sizes: [1.6, 1], panes: [{ type: "manager" }, { split: "col", sizes: [1.2, 1], panes: [{ type: "plugin", plugin: "gh-prs" }, { type: "plugin", plugin: "battery" }] }] } },
  focus: { desc: "one terminal, nothing else", cwd: "inherit", root: T_("shell") },
};
let startup = "dev", selectedT = "dev", undoBuf = null;

function tplToTree(n, cwd) {
  if (n.split) return { kind: "split", dir: n.split, sizes: [...n.sizes], children: n.panes.map(c => tplToTree(c, cwd)) };
  const p = n.type === "terminal" ? createTermPane(n.cwd || cwd, { title: n.title, run: n.run }) : n.type === "widget" ? createWidgetPane(n.widget)
    : n.type === "manager" ? createManagerPane() : createPluginPane(n.plugin);
  return leaf(p);
}
const r2 = x => Math.round(x * 100) / 100;
function treeToTpl(n, cwd) {
  if (n.kind === "split") return { split: n.dir, sizes: n.sizes.map(r2), panes: n.children.map(c => treeToTpl(c, cwd)) };
  const p = n.pane;
  if (p.kind === "term") return T_(p.customTitle, p.running?.cmd, p.cwd !== cwd ? p.cwd : null);
  if (p.kind === "widget") return { type: "widget", widget: p.widget };
  if (p.kind === "manager") return { type: "manager" };
  return { type: "plugin", plugin: p.plugin };
}
function markTabLayout(tab, name) {
  tab.layout = name; tab.el.querySelector(".lt")?.remove();
  if (name) tab.el.querySelector(".x").insertAdjacentHTML("beforebegin", `<span class="lt" title="opened from layout ${esc(name)}">⊞</span>`);
}
function openLayout(name, mode = "new-tab") {
  const T = TEMPLATES[name]; if (!T) return;
  const cwd = T.cwd === "inherit" ? (lastTerm?.cwd || "~") : T.cwd;
  if (mag) unmagnify(true);
  const root = tplToTree(T.root, cwd); let tab;
  if (mode === "replace-tab") {
    tab = activeTab;
    leaves(tab.root).forEach(p => { p.interrupted = true; p.onClose?.(); panes.delete(p.id); });
    tab.root = root; tab.focused = null; renderTab(tab); activate(tab);
  } else tab = newTab(root);
  markTabLayout(tab, name);
  leaves(root).forEach(p => p.kind === "term" && p.runOnOpen && execute(p, p.runOnOpen));
  toast(`opened layout <b>${esc(name)}</b> ${mode === "replace-tab" ? "in this tab" : "in a new tab"} · cwd ${esc(cwd)}`);
}
function thumb(n) {
  if (n.split) return `<div class="split ${n.split}" style="flex:1">${n.panes.map((c, i) => `<div style="flex:${n.sizes?.[i] ?? 1} 1 0px;display:flex">${thumb(c)}</div>`).join("")}</div>`;
  const icon = n.type === "terminal" ? "›_" : n.type === "manager" ? "⬡" : n.type === "widget" ? (WIDGETS[n.widget]?.icon || "▢") : (PLUGINS[n.plugin]?.icon || "⬡");
  return `<div class="tp ${n.type}" style="flex:1">${icon}</div>`;
}
function toToml(name, t) {
  const q = s => `"${String(s).replace(/"/g, '\\"')}"`;
  const L = [`[layouts.${name}]`, `description = ${q(t.desc)}`, `cwd = ${q(t.cwd)}${t.cwd === "inherit" ? "          # cwd of the pane you open it from" : ""}`, `open_in = "new-tab"         # new-tab | replace-tab`];
  if (t.key) L.push(`key = ${q(t.key)}`);
  if (name === startup) L.splice(1, 0, `# startup layout:  startup_layout = "${name}"  in [general]`);
  const walk = (n, path, arr) => {
    L.push("", arr ? `[[${path}]]` : `[${path}]`);
    if (n.split) { L.push(`split = "${n.split}"              # row = side by side, col = stacked`, `sizes = [${n.sizes.map(r2).join(", ")}]`); n.panes.forEach(c => walk(c, path + ".panes", true)); }
    else { L.push(`type = "${n.type}"`); ["title", "run", "widget", "plugin", "cwd"].forEach(k => n[k] && L.push(`${k} = ${q(n[k])}`)); }
  };
  walk(t.root, `layouts.${name}.root`, false);
  return L.join("\n");
}
function hlToml2(s) {
  return s.split("\n").map(l => {
    const ci = l.search(/\s#|^#/), code = ci >= 0 ? l.slice(0, ci) : l, com = ci >= 0 ? l.slice(ci) : "";
    let h = esc(code).replace(/(&quot;[^&]*&quot;|"[^"]*")/g, '<span class="s">$1</span>');
    h = /^\[/.test(code) ? `<span class="h">${h}</span>` : h.replace(/^(\s*\w+)(\s*=)/, '<span class="k">$1</span>$2');
    return h + (com ? `<span class="c">${esc(com)}</span>` : "");
  }).join("\n");
}
function renderLayouts() {
  if (!TEMPLATES[selectedT]) selectedT = Object.keys(TEMPLATES)[0] || null;
  $("#cards").innerHTML = (Object.entries(TEMPLATES).map(([k, t]) => `<div class="lcard${k === selectedT ? " on" : ""}" data-t="${esc(k)}"><button class="del" data-del="${esc(k)}" title="delete layout">✕</button><div class="thumb">${thumb(t.root)}</div>
    <div class="nm"><span>${esc(k)}${k === startup ? ' <span class="acc2" title="startup layout">★</span>' : ""}</span><span class="k">${t.key || ""}</span></div><div class="ds">${esc(t.desc)}</div></div>`).join("")
    || `<div class="dim" style="grid-column:1/-1;font-size:12px">no layouts left — save a tab, or undo</div>`) + `<div class="lcard save" id="saveCard">＋<br>save current tab<br>as layout</div>`;
  $("#startup").innerHTML = `<option value="">nothing (one terminal)</option>` + Object.keys(TEMPLATES).map(k => `<option${k === startup ? " selected" : ""}>${esc(k)}</option>`).join("");
  $("#lacts").innerHTML = selectedT ? `<button class="v-btn pri" data-la="new">open in new tab</button><button class="v-btn" data-la="replace">replace current tab</button><span class="dim" style="font-size:11px">${esc(selectedT)} · double-click a card to open</span>` : "";
  $("#ltoml").innerHTML = selectedT ? hlToml2(toToml(selectedT, TEMPLATES[selectedT])) : "";
}
$("#cards").addEventListener("click", e => {
  if (e.target.dataset.del) return deleteLayout(e.target.dataset.del);
  if (e.target.closest("#saveCard")) return startSave();
  const c = e.target.closest("[data-t]"); if (c) { selectedT = c.dataset.t; renderLayouts(); }
});
$("#cards").addEventListener("dblclick", e => { const c = e.target.closest("[data-t]"); if (c && !e.target.dataset.del) { hideLayer("layouts", false); openLayout(c.dataset.t); } });
$("#lacts").addEventListener("click", e => { const a = e.target.dataset.la; if (a) { hideLayer("layouts", false); openLayout(selectedT, a === "new" ? "new-tab" : "replace-tab"); } });
function setStartup(k) { startup = k; if (openLayer === "layouts") renderLayouts(); toast(startup ? `next launch opens layout <b>${esc(startup)}</b>` : "next launch opens a single terminal"); }
$("#startup").onchange = e => setStartup(e.target.value);
function startSave() { if (openLayer !== "layouts") showLayer("layouts"); $("#savebox").classList.add("show"); const i = $("#saveName"); i.value = ""; i.focus(); }
function doSave() {
  const name = $("#saveName").value.trim().toLowerCase().replace(/[^\w-]+/g, "-"); if (!name) return;
  const tab = activeTab, cwd = lastTerm?.cwd || "~";
  TEMPLATES[name] = { desc: `saved from tab “${tab.label.textContent}”`, cwd, root: treeToTpl(tab.root, cwd) };
  selectedT = name; $("#savebox").classList.remove("show"); markTabLayout(tab, name); renderLayouts();
  toast(`saved layout <b>${esc(name)}</b> (current split sizes and running commands included) → config.toml`);
}
$("#saveOk").onclick = doSave; $("#saveCancel").onclick = () => $("#savebox").classList.remove("show");
$("#saveName").addEventListener("keydown", e => { if (e.key === "Enter") doSave(); });
function deleteLayout(name) {
  if (!TEMPLATES[name]) return;
  undoBuf = { name, t: TEMPLATES[name], idx: Object.keys(TEMPLATES).indexOf(name), wasStartup: startup === name };
  delete TEMPLATES[name];
  if (startup === name) startup = "";
  tabs.forEach(tb => { if (tb.layout === name) markTabLayout(tb, null); });
  if (openLayer === "layouts") renderLayouts(); if (openLayer === "plusmenu") renderPlus();
  toast(`deleted layout <b>${esc(name)}</b>${undoBuf.wasStartup ? " · startup reset to one terminal" : ""}<button id="undoBtn">undo</button>`, 6000);
  $("#undoBtn").onclick = undoDelete;
}
function undoDelete() {
  if (!undoBuf) return;
  const { name, t, idx, wasStartup } = undoBuf, entries = Object.entries(TEMPLATES);
  entries.splice(idx, 0, [name, t]);
  Object.keys(TEMPLATES).forEach(k => delete TEMPLATES[k]); entries.forEach(([k, v]) => TEMPLATES[k] = v);
  if (wasStartup) startup = name;
  selectedT = name; undoBuf = null;
  if (openLayer === "layouts") renderLayouts(); if (openLayer === "plusmenu") renderPlus();
  toast(`restored layout <b>${esc(name)}</b>`);
}

/* ＋ ▾ menu (§10) */
function renderPlus() {
  $("#plusMenu").innerHTML = `<div class="mhd"><span>tabs &amp; layouts</span><button class="sclose" data-close title="Close (Esc)">✕</button></div>
    <div class="mi" data-new><span>New tab</span><span class="k">⌘T</span></div><div class="sep"></div><div class="grp">open layout</div>`
    + (Object.entries(TEMPLATES).map(([k, t]) => `<div class="mi" data-open="${esc(k)}"><span>⊞ ${esc(k)}</span><span class="k">${t.key || ""} <button class="del" data-del="${esc(k)}" title="delete layout">✕</button></span></div>`).join("")
       || `<div class="mi" style="cursor:default"><span class="dim">no layouts</span></div>`)
    + `<div class="sep"></div><div class="mi" data-save><span>Save this tab as layout…</span></div><div class="mi" data-drawer><span>Layouts drawer…</span><span class="k">⊞ in the rail</span></div>`;
}
$("#plusMenu").addEventListener("click", e => {
  if (e.target.dataset.del) return deleteLayout(e.target.dataset.del);            // menu stays open
  if (e.target.closest("[data-close]")) return hideLayer("plusmenu");
  const m = e.target.closest(".mi"); if (!m) return;
  if (m.dataset.new != null) { hideLayer("plusmenu", false); newTab(); }
  else if (m.dataset.open) { hideLayer("plusmenu", false); openLayout(m.dataset.open); }
  else if (m.dataset.save != null) startSave();
  else if (m.dataset.drawer != null) showLayer("layouts");
});

/* =================================================================== command palette (§9) */
let palSel = 0, palList = [], palStage = null;
const demoKey = k => k ? `${k}` : "";
const layoutItems = (fn, danger) => Object.entries(TEMPLATES).map(([k, t]) => ({ label: k, hint: t.desc + (k === startup ? " · ★ startup" : ""), danger, run: () => fn(k) }));
function palCommands() {
  const p = activeTab?.focused, term = p?.kind === "term";
  const dockerInst = [...(PLUGINS.docker?.instances || [])].find(i => i.state === "running");
  return [
    ...Object.entries(TEMPLATES).map(([k, t]) => ({ grp: "layouts", label: `Layout: open ${k}`, key: demoKey(t.key), run: () => openLayout(k) })),
    { grp: "layouts", label: "Layout: open in this tab…", pick: () => ({ title: "Replace this tab with which layout?", items: layoutItems(k => openLayout(k, "replace-tab")) }) },
    { grp: "layouts", label: "Layout: save current tab as layout…", run: startSave },
    { grp: "layouts", label: "Layout: delete…", pick: () => ({ title: "Delete which layout? (you can undo)", items: layoutItems(deleteLayout, true) }) },
    { grp: "layouts", label: "Layout: set startup layout…", pick: () => ({ title: "Open which layout on launch?", items: [{ label: "nothing", hint: "one terminal", run: () => setStartup("") }, ...layoutItems(setStartup)] }) },
    ...(undoBuf ? [{ grp: "layouts", label: `Layout: undo delete (${undoBuf.name})`, run: undoDelete }] : []),
    { grp: "layouts", label: "Layouts: show/hide drawer", key: "demo ⌥L", run: () => toggleLayer("layouts") },
    { grp: "tabs & panes", label: "New tab", key: "⌘T", run: () => newTab() },
    { grp: "tabs & panes", label: "Go to tab…", pick: () => ({ title: "Which tab?", items: tabs.map((t, i) => ({ label: `${i + 1}  ${t.label.textContent}`, hint: `${leaves(t.root).length} panes`, run: () => activate(t) })) }) },
    { grp: "tabs & panes", label: "Focus pane…", pick: () => ({ title: "Which pane in this tab?", items: leaves(activeTab.root).map((x, i) => ({ label: `${i + 1}  ${x.titleEl.textContent}`, hint: x.cwd || x.kind, run: () => focusPane(x) })) }) },
    { grp: "tabs & panes", label: "Split right", key: "⌘D", run: () => splitFocused("row") },
    { grp: "tabs & panes", label: "Split down", key: "⌘⇧D", run: () => splitFocused("col") },
    { grp: "tabs & panes", label: "New terminal pane", key: "⌘N", run: () => splitFocused() },
    { grp: "tabs & panes", label: mag ? "Restore magnified pane" : "Magnify pane", key: "⌘⇧↩", run: () => magnify(activeTab.focused) },
    { grp: "tabs & panes", label: "Close pane", key: "⌘W", run: () => closePane(activeTab.focused) },
    { grp: "tabs & panes", label: "Open widget…", pick: () => ({ title: "Open which widget as a pane?", items: Object.entries(WIDGETS).map(([k, w]) => ({ label: `${w.icon} ${w.title}`, run: () => openFromRail(k) })) }) },
    { grp: "tabs & panes", label: "Open plugin…", pick: () => ({ title: "Open which plugin as a pane?", items: Object.values(PLUGINS).filter(d => d.kind === "widget" && d.enabled).map(d => ({ label: `${d.icon} ${d.name}`, hint: d.description, run: () => openFromRail(null, d.name) })) }) },
    { grp: "tabs & panes", label: "Plugin manager", run: () => openFromRail("manager") },
    { grp: "blocks & search", label: "Search this pane", key: "⌘F", run: () => paneFind(activeTab.focused) },
    { grp: "blocks & search", label: "Search all terminal panes", key: "⌘⇧F", run: () => showLayer("gsearch") },
    ...(term ? [
      { grp: "blocks & search", label: "Filter lines in current block", key: "⌥⌘F", run: () => lineFilter(p, currentBlock(p, 20)) },
      { grp: "blocks & search", label: "Fold / unfold current block", key: "⌘.", run: () => foldCurrent(p) },
      { grp: "blocks & search", label: `Auto-fold: turn ${p.autoFold ? "off" : "on"}`, key: "⇧⌘.", run: () => toggleAutoFold(p) },
      { grp: "blocks & search", label: "Clear blocks", key: "⌘K", run: () => { p.blocks = []; renderPane(p); } },
      ...(hasFilters(p) ? [{ grp: "blocks & search", label: "Clear remembered filters", run: () => clearFilters(p) }] : []),
    ] : []),
    { grp: "look", label: "Theme drawer", key: "⌘,", run: () => showLayer("theme") },
    { grp: "look", label: "Theme: switch preset…", pick: () => ({ title: "Theme preset", items: Object.keys(PRESETS).map(n => ({ label: n, hint: n === theme.name ? "current" : "", run: () => { theme = { name: n, ...structuredClone(PRESETS[n]) }; applyTheme(); rerenderPlugins(); } })) }) },
    { grp: "help", label: "Keybindings", run: () => showLayer("keys") },
    { grp: "help", label: `Spec labels: ${document.body.classList.contains("spec") ? "off" : "on"}`, key: "demo ⌥S", run: toggleSpec },
    { grp: "docker", src: true, label: "Docker: restart container…", pick: () => ({ title: "Restart which container? (choices come from the docker plugin)", items: DOCKER.map((c, i) => ({ label: c.name, hint: c.up, run: () => {
        if (!dockerInst) return toast("docker plugin isn't running — open its pane first");
        hostSend(dockerInst, { type: "event", event: "click", target: "restart", data: { index: i, row: [c.name, c.image, c.up] } });
      } })) }) },
    { grp: "gh-prs", src: true, label: "PRs: open in browser…", pick: () => ({ title: "Which PR?", items: [["#131", "Resizable split panes"], ["#129", "Plugin host over stdio"], ["#126", "Glass theme tokens"]].map(([n, t]) => ({ label: `${n} ${t}`, run: () => toast(`would open PR ${n}`) })) }) },
  ];
}
function score(q, s) {   // substring > word starts > consecutive > scattered; -1 = no match
  q = q.toLowerCase(); s = s.toLowerCase(); if (!q) return 0;
  const sub = s.indexOf(q); if (sub >= 0) return 1000 - sub;
  let i = 0, sc = 0, prev = -2;
  for (let j = 0; j < s.length && i < q.length; j++) if (s[j] === q[i]) { sc += (j === 0 || /[\s:\-]/.test(s[j - 1])) ? 10 : j === prev + 1 ? 5 : 1; prev = j; i++; }
  return i === q.length ? sc : -1;
}
function renderPal() {
  const q = $("#palQ").value, src = palStage ? palStage.items : palCommands();
  palList = q ? src.map(c => [score(q, c.label), c]).filter(x => x[0] >= 0).sort((a, b) => b[0] - a[0]).map(x => x[1]) : src;
  palSel = clamp(palSel, 0, Math.max(0, palList.length - 1));
  $("#palStage").hidden = !palStage;
  if (palStage) $("#palStage").innerHTML = `<span>‹</span><b>${esc(palStage.title)}</b><span style="margin-left:auto">⌫ back</span>`;
  $("#palBack").textContent = palStage ? "esc / ⌫ back" : "esc close";
  $("#palQ").placeholder = palStage ? "filter…" : "type a command…";
  let g = null, h = "";
  palList.forEach((c, i) => {
    if (!palStage && !q && c.grp !== g) { g = c.grp; h += `<div class="grp">${esc(g)}</div>`; }
    h += `<div class="it${i === palSel ? " on" : ""}${c.danger ? " danger" : ""}" data-i="${i}"><span>${c.danger ? '<span class="err">✕ </span>' : ""}${esc(c.label)}${c.pick ? " …" : ""}${c.src ? `<span class="src">plugin</span>` : q && !palStage ? `<span class="src" style="color:var(--fg-dim)">${esc(c.grp)}</span>` : ""}${c.hint ? `<span class="hint">${esc(c.hint)}</span>` : ""}</span><span class="k">${esc(c.key || "")}</span></div>`;
  });
  $("#palItems").innerHTML = h || `<div class="grp">${palStage && !palStage.items.length ? "nothing to choose" : "no matches"}</div>`;
  $("#palItems").querySelector(".on")?.scrollIntoView({ block: "nearest" });
}
function runPal(i) {
  const c = palList[i]; if (!c) return;
  if (c.pick) { palStage = c.pick(); $("#palQ").value = ""; palSel = 0; renderPal(); return; }
  hideLayer("palette"); c.run();
}
function palBack() { palStage = null; $("#palQ").value = ""; palSel = 0; renderPal(); }
$("#palQ").addEventListener("input", () => { palSel = 0; renderPal(); });
$("#palQ").addEventListener("keydown", e => {
  if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); palSel = clamp(palSel + (e.key === "ArrowDown" ? 1 : -1), 0, palList.length - 1); renderPal(); }
  else if (e.key === "Enter") { e.preventDefault(); runPal(palSel); }
  else if (e.key === "Backspace" && palStage && !e.target.value) { e.preventDefault(); palBack(); }
});
$("#palItems").addEventListener("click", e => { const it = e.target.closest("[data-i]"); if (it) runPal(+it.dataset.i); });
$("#palItems").addEventListener("mousemove", e => { const it = e.target.closest("[data-i]"); if (it && +it.dataset.i !== palSel) { palSel = +it.dataset.i; renderPal(); } });

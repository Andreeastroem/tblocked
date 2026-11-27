/* =================================================================== 07: extra fake world */
Object.assign(FS, {
  "~/code": ["tblocked/", "dotfiles/", "api/", "web/"],
  "~/code/api": ["Makefile", "Dockerfile", "go.mod", "cmd/", "internal/"],
  "~/code/web": ["package.json", "vite.config.ts", "src/", "node_modules/"],
});
Object.assign(BRANCH, { "~/code/api": "main", "~/code/web": "feat/charts" });
COMMANDS.push("cargo test", "cargo watch -x check", "kubectl logs api-7d9f8-x2kq", "make deploy", "seq", "vim src/term.rs", "npm run dev", "psql orders_dev");
history.push("cargo test", "kubectl logs api-7d9f8-x2kq --since=1h", "vim src/term.rs");
// context chips contributed by (fake) chip plugins — §8.4: short command on cd, cached
const PLUGIN_CHIPS = { "~/code/tblocked": [{ t: "🦀 1.83" }], "~/code/api": [{ t: "⎈ prod-eu", warn: true }, { t: "☁ aws: dev" }], "~/code/web": [{ t: "⬢ node 20.11" }] };
const TERM_RS = `use crate::grid::Grid;
use crate::pty::Pty;
use std::io;

/// One terminal pane: a PTY plus the blocks parsed from its output.
pub struct Term {
    pty: Pty,
    blocks: Vec<Block>,
    cols: u16,
    rows: u16,
}

pub struct Block {
    pub command: String,
    pub exit: Option<i32>,
    pub grid: Grid,
}

impl Term {
    pub fn new(cols: u16, rows: u16) -> io::Result<Self> {
        let pty = Pty::spawn("zsh", cols, rows)?;
        Ok(Self { pty, blocks: Vec::new(), cols, rows })
    }

    pub fn on_osc133(&mut self, mark: char) {
        match mark {
            'A' => {} // prompt start
            'C' => self.blocks.push(Block::start()),
            'D' => self.finish_block(),
            _ => {}
        }
    }

    /// Resize the PTY and reflow every block grid.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows = rows;
        self.pty.resize(cols, rows);
        for block in &mut self.blocks {
        grid.resize(cols, rows);
        }
    }

    fn finish_block(&mut self) {
        if let Some(b) = self.blocks.last_mut() {
            b.exit = Some(self.pty.last_status());
        }
    }
}`.split("\n");

/* commands added in 07; everything else falls through to demo 03's run() (renamed run03) */
async function* run(p, cmdline) {
  const [cmd, ...args] = cmdline.trim().split(/\s+/);
  const lines = async function* (arr, chunk = 40, ms = 30) { for (let i = 0; i < arr.length; i += chunk) { if (p.interrupted) return; yield arr.slice(i, i + chunk).join("\n"); await sleep(ms); } };
  if (cmd === "cargo" && args[0] === "build") {
    if (p.cwd !== "~/code/tblocked") { yield `error: could not find \`Cargo.toml\` in \`${p.cwd}\``; return 101; }
    for (const l of CARGO_BUILD) { await sleep(l.startsWith("   Compiling") ? 600 : 40); if (p.interrupted) return 130; yield l; }
    return 101;
  }
  if (cmd === "cargo" && args[0] === "test") { await sleep(500); yield* lines(cargoTest(), 25, 60); return 0; }
  if (cmd === "cargo" && args[0] === "watch") {
    while (!p.interrupted) { yield "[Running 'cargo check']\n    Checking tblocked v0.1.0\n    Finished `dev` profile in 0.84s\n[Finished running. Exit status: 0]"; for (let i = 0; i < 40 && !p.interrupted; i++) await sleep(100); }
    return 130;
  }
  if (cmd === "kubectl") { await sleep(300); yield* lines(kubeLogs(), 60, 40); return 0; }
  if (cmd === "make") { for (const l of MAKE_DEPLOY) { await sleep(120); if (p.interrupted) return 130; yield l; } return 2; }
  if (cmd === "seq") { yield* lines(Array.from({ length: Math.min(+args[0] || 10, 20000) }, (_, i) => String(i + 1)), 500, 10); return 0; }
  if (cmd === "npm" && args[0] === "run") {
    yield "  VITE v5.4.10  ready in 412 ms\n  ➜  Local:   http://localhost:5173/";
    while (!p.interrupted) { for (let i = 0; i < 50 && !p.interrupted; i++) await sleep(100); if (!p.interrupted) yield `[vite] hmr update /src/${pick(["App.tsx", "components/Chart.tsx", "main.tsx"])}`; }
    return 130;
  }
  if (cmd === "psql") {   // interactive program: while it runs, keys would go to it (HANDOVER risk 2)
    yield "psql (16.4)\nType \"help\" for help.\n\norders_dev=#";
    while (!p.interrupted) await sleep(150);
    return 130;
  }
  if (cmd === "top" || cmd === "htop") { await new Promise(res => openAlt(p, { type: "top" }, res)); yield "[top exited]"; return 0; }
  if (cmd === "vim" || cmd === "nvim" || cmd === "vi") {
    const m = /cursor\((\d+),\s*(\d+)\)/.exec(cmdline) || /\+(\d+)/.exec(cmdline);
    const file = args.filter(a => !a.startsWith("+") && !a.startsWith('"') && !/^\d+\)"?$/.test(a)).pop() || "[No Name]";
    await new Promise(res => openAlt(p, { type: "vim", file, line: m ? +m[1] : 1, col: m && m[2] ? +m[2] : 1 }, res));
    yield `[vim exited: ${file}]`; return 0;
  }
  return yield* run03(p, cmdline);
}

/* =================================================================== full-screen apps (alt screen) */
// They cover the pane body (header stays). Esc goes to the app (§14.1) — the global Esc handler steps aside while p.alt is set.
function openAlt(p, app, done) {
  const ov = document.createElement("div"); ov.className = "alt" + (app.type === "vim" ? " vim" : ""); ov.tabIndex = -1;
  p.body.appendChild(ov); p.alt = ov;
  const close = () => { ov.remove(); p.alt = p.altRender = null; if (activeTab?.focused === p) p.ta.focus(); done(); };
  if (app.type === "top") {
    p.altRender = () => {
      const bar = (v, max, w = 30) => { const n = Math.round(v / max * w); return `<span class="c-acc">${"|".repeat(n)}</span>${" ".repeat(w - n)}`; };
      const rows = [...sim.procs].sort((a, b) => b.c - a.c).map((x, i) => `${String(400 + i * 37).padStart(5)}  ${x.n.padEnd(16)} ${x.c.toFixed(1).padStart(5)}  ${x.m.padStart(7)}`);
      ov.innerHTML = `<span class="c-acc2">top</span> — ${sim.procs.length} processes          <span class="c-dim">q to quit · Esc goes to the app</span>\n\nCPU [${bar(sim.cpu, 100)}] ${Math.round(sim.cpu)}%\nMEM [${bar(sim.mem, 16)}] ${sim.mem.toFixed(1)}/16 GB\n\n<span class="c-dim">  PID  COMMAND           %CPU      MEM</span>\n` + rows.join("\n");
    };
    p.altRender();
    ov.addEventListener("keydown", e => { if (e.key === "q" || (e.ctrlKey && e.key === "c")) { e.preventDefault(); close(); } else if (e.key === "Escape") toast("Esc went to <b>top</b> (§14.1) — press q to quit"); });
  } else {
    const buf = app.file.endsWith("term.rs") ? TERM_RS : ["// " + app.file, "", "(fake buffer)"];
    const st = { mode: "NORMAL", cmd: null, line: clamp(app.line, 1, buf.length), col: app.col, msg: `"${app.file}" ${buf.length}L` };
    const render = () => {
      const h = Math.max(5, Math.floor((ov.clientHeight - 60) / 19.5)), top = clamp(st.line - Math.floor(h / 2), 1, Math.max(1, buf.length - h + 1));
      let rows = "";
      for (let n = top; n < top + h; n++) {
        if (n > buf.length) { rows += `<div class="vtilde">~</div>`; continue; }
        const t = buf[n - 1], cur = n === st.line, c = clamp(st.col, 1, Math.max(1, t.length)) - 1;
        const text = cur ? esc(t.slice(0, c)) + `<span class="vcur">${esc(t[c] || " ")}</span>` + esc(t.slice(c + 1)) : esc(t);
        rows += `<div class="vl${cur ? " cur" : ""}"><span class="vn">${n}</span>${text}</div>`;
      }
      ov.innerHTML = `<div class="vbuf">${rows}</div><div class="vstat${st.mode === "INSERT" ? " insert" : ""}"><span>-- ${st.mode} --  ${esc(app.file)}</span><span>${st.line}:${st.col}</span></div>
        <div class="vcmd">${st.cmd !== null ? ":" + esc(st.cmd) + "▍" : esc(st.msg)}</div><div class="vhint">fake vim · Esc stays in vim (§14.1) · i insert · j/k move · :q quit</div>`;
    };
    ov.addEventListener("keydown", e => {
      if (e.metaKey) return;
      e.preventDefault();
      if (st.cmd !== null) {
        if (e.key === "Enter") { const c = st.cmd.trim(); st.cmd = null; if (/^(q!?|wq|x)$/.test(c)) return close(); st.msg = `E492: Not an editor command: ${c}`; }
        else if (e.key === "Escape") st.cmd = null;
        else if (e.key === "Backspace") st.cmd = st.cmd.slice(0, -1);
        else if (e.key.length === 1) st.cmd += e.key;
      } else if (e.key === "Escape") { st.mode = "NORMAL"; st.msg = "Esc went to vim, not to tblocked (§14.1)"; }
      else if (st.mode === "INSERT") st.msg = "(typing is not simulated — Esc, then :q)";
      else if (e.key === ":") { st.cmd = ""; }
      else if (e.key === "i") { st.mode = "INSERT"; st.msg = ""; }
      else if (e.key === "j" || e.key === "ArrowDown") st.line = Math.min(buf.length, st.line + 1);
      else if (e.key === "k" || e.key === "ArrowUp") st.line = Math.max(1, st.line - 1);
      else if (e.key === "h" || e.key === "ArrowLeft") st.col = Math.max(1, st.col - 1);
      else if (e.key === "l" || e.key === "ArrowRight") st.col++;
      render();
    });
    requestAnimationFrame(render);
  }
  if (activeTab?.focused === p) ov.focus();
}

/* =================================================================== panes */
let paneSeq = 0, lastTerm = null;
const panes = new Map();

// Pane header per §14.5: number · icon · title (+cwd) · [filter chip] · [plugin status dot] · auto-fold · ⌕ · ⌕⌕ · ⋯ · ⤢ · ✕
function paneShell(kind, icon, title) {
  const el = document.createElement("div"); el.className = "pane " + kind; el.tabIndex = -1;
  el.innerHTML = `<div class="phead" data-spec="§14.5 pane header"><span class="pnum"></span><span class="picon">${icon}</span><span class="ptitle">${esc(title)}</span><span class="psub"></span>
    <span class="fchip" title="Filters remembered for this pane (§4) — click to edit"></span><span class="hdot" title="plugin process status"></span><span class="sp"></span>
    <span class="hbtns"><button data-a="fold" class="sec termonly" title="Auto-fold long output (⇧⌘.)"></button><button data-a="find" class="sec" title="Search this pane (⌘F)">⌕</button><button data-a="gfind" class="sec" title="Search all terminal panes (⌘⇧F)">⌕⌕</button>
    <button data-a="more" class="more" title="More">⋯</button><button data-a="mag" title="Magnify (⌘⇧↩ · ⌘M)">⤢</button><button data-a="close" title="Close (⌘W)">✕</button></span></div><div class="pbody"></div>`;
  const p = { id: ++paneSeq, kind, el, body: el.querySelector(".pbody"), titleEl: el.querySelector(".ptitle") };
  panes.set(p.id, p);
  el.addEventListener("mousedown", e => { if (!e.target.closest(".phead button, .fchip")) focusPane(p, !e.target.closest(".list, textarea, .alt, input, .find, .pview, .mgr, select")); });
  const head = el.querySelector(".phead");
  head.addEventListener("click", e => {
    if (e.target.closest(".fchip")) { if (e.target.dataset.clear != null) clearFilters(p); else openFind(p); return; }
    const b = e.target.closest("[data-a]"); if (!b) return;
    focusPane(p, false);
    ({ mag: () => magnify(p), close: () => closePane(p), fold: () => toggleAutoFold(p), find: () => paneFind(p),
       gfind: () => showLayer("gsearch"), more: () => openPaneMenu(p, b) })[b.dataset.a]?.();
  });
  head.addEventListener("dblclick", e => { if (!e.target.closest("button, .fchip")) magnify(p); });
  return p;
}
const paneFind = p => p.kind === "term" ? openFind(p) : openPaneFind(p);

function createWidgetPane(type) {
  const W = WIDGETS[type], p = paneShell("widget", W.icon, W.title);
  p.widget = type; p.body.innerHTML = `<div class="wbody" data-spec="§6 widget">${W.html}</div>`;
  requestAnimationFrame(() => W.update(p.body));
  return p;
}

function createTermPane(cwd = "~", opts = {}) {
  const p = paneShell("term", "›_", "zsh");
  p.body.innerHTML = `
    <div class="find" data-spec="§4 search bar">
      <div class="frow">
        <div class="fbox"><span class="dim">⌕</span><input class="q" placeholder="search blocks…  (↩ / ⇧↩)" spellcheck="false" autocomplete="off"></div>
        <button class="tog" data-t="cas" title="Match case (⌥C)">Aa</button><button class="tog" data-t="regex" title="Regex (⌥R)">.*</button>
        <span class="seg sscope"><button data-s="all" class="on">all</button><button data-s="cmd">commands</button><button data-s="out">output</button></span>
        <button class="tog" data-t="only" title="Only matching blocks (⌥L)">only matching</button>
        <span class="count"></span>
        <button class="tog" data-nav="-1" title="Previous (⇧↩ · ⇧⌘G)">↑</button><button class="tog" data-nav="1" title="Next (↩ · ⌘G)">↓</button><button class="tog" data-fclose title="Close (Esc)">✕</button>
      </div>
      <div class="frow"><span class="flabel">filter</span>
        <span class="seg fstatus"><button data-v="all" class="on">all</button><button data-v="fail">✗ failed</button><button data-v="ok">✓ ok</button></span>
        <button class="tog fslow" title="Only blocks slower than 1s">slow &gt; 1s</button><select class="fcwd"></select><span class="fsum"></span></div>
    </div>
    <div class="listwrap" data-spec="§3 blocks"><div class="list"></div><div class="gutter" data-spec="§4 markers"></div></div>
    <div class="editor" data-spec="§5 input editor">
      <div class="ctx" data-spec="§5 · §8.4 chips"><span class="chip cwd"></span><span class="chip git"></span><span class="pchips"></span><span class="chip run" style="display:none"></span></div>
      <div class="inrow"><span class="prompt">❯</span><div class="field"><div class="mirror"></div><textarea rows="1" spellcheck="false" autocapitalize="off" autocomplete="off"></textarea></div></div>
      <div class="hint"></div>
    </div>`;
  Object.assign(p, {
    cwd, customTitle: opts.title, runOnOpen: opts.run,
    blocks: [], S: { open: false, q: "", cas: false, regex: false, scope: "all", only: false, matches: [], cur: -1, err: false },
    F: { status: "all", slow: false, cwd: "all" }, autoFold: true, selected: null, byLine: new Map(), byBlock: new Map(),
    blocksEl: p.body.querySelector(".list"), gutterEl: p.body.querySelector(".gutter"), findEl: p.body.querySelector(".find"),
    ta: p.body.querySelector("textarea"), mirror: p.body.querySelector(".mirror"), hint: p.body.querySelector(".hint"),
    editorEl: p.body.querySelector(".editor"), histIdx: null, draft: "", running: null,
  });
  const ta = p.ta;
  ta.addEventListener("keydown", e => onEditorKey(p, e));
  ta.addEventListener("input", () => { p.histIdx = null; renderEditor(p); p.editorEl.classList.add("typing"); clearTimeout(p.typT); p.typT = setTimeout(() => p.editorEl.classList.remove("typing"), 600); });
  ta.addEventListener("keyup", () => renderEditor(p));
  ta.addEventListener("click", () => renderEditor(p));
  ta.addEventListener("focus", () => p.editorEl.classList.add("active"));
  ta.addEventListener("blur", () => p.editorEl.classList.remove("active"));
  p.el.addEventListener("keydown", e => onBlockKey(p, e));
  wireFind(p); wireList(p);
  p.onClose = () => { p.interrupted = true; };
  updateCtx(p); renderEditor(p); syncHeader(p);
  return p;
}

function updateCtx(p) {
  p.body.querySelector(".cwd").textContent = p.cwd;
  const g = p.body.querySelector(".git"), b = BRANCH[p.cwd];
  g.style.display = b ? "" : "none"; g.textContent = b ? "⎇ " + b : "";
  p.body.querySelector(".pchips").innerHTML = (PLUGIN_CHIPS[p.cwd] || []).map(c => `<span class="chip" style="color:${c.warn ? "var(--warn)" : "var(--fg)"};box-shadow:inset 0 0 0 1px color-mix(in srgb, ${c.warn ? "var(--warn)" : "var(--accent-2)"} 45%, transparent)" title="context chip from a plugin (§8.4)">${esc(c.t)}</span>`).join(" ");
  p.titleEl.textContent = p.customTitle || "zsh";
  p.el.querySelector(".psub").textContent = p.cwd;
  const tab = tabOf(p); if (tab) updateTabLabel(tab);
}

function focusPane(p, focusInput = true) {
  const tab = p && tabOf(p); if (!tab) return;
  tab.focused = p;
  tab.view.querySelectorAll(".pane.focused").forEach(x => x.classList.remove("focused"));
  p.el.classList.add("focused");
  if (p.kind === "term") lastTerm = p;
  const modal = openLayer === "palette" || openLayer === "gsearch";
  if (focusInput && !modal) {
    if (p.alt) p.alt.focus({ preventScroll: true });
    else if (p.kind === "term" && !p.selected) p.ta.focus({ preventScroll: true });
    else p.el.focus({ preventScroll: true });
  }
  updateTabLabel(tab); updateStatus(); redrawWidgets(); broadcastContext();
}

/* =================================================================== blocks engine (demo 05, per pane) */
const FOLD_AT = 300, HEAD = 12, TAIL = 8;
let blockSeq = 0;
const newBlock = (p, cmd) => ({ id: ++blockSeq, cmd, cwd: p.cwd, exit: null, dur: 0, at: new Date().toTimeString().slice(0, 5), lines: [], collapsed: false, fold: null, lf: null, running: false, plug: null, json: false });
const canFold = b => b.lines.length > HEAD + TAIL + 4;
const isFolded = (p, b) => !b.running && canFold(b) && (b.fold ?? (p.autoFold && b.lines.length > FOLD_AT));
const okExit = b => (b.exit ?? 0) === 0;
const passesFilter = (p, b) => (p.F.status === "all" || (p.F.status === "fail" ? !okExit(b) : okExit(b))) && (!p.F.slow || b.dur > 1000) && (p.F.cwd === "all" || b.cwd === p.F.cwd);
const isVisibleB = (p, b) => passesFilter(p, b) && (!(p.S.open && p.S.only && p.S.q) || p.byBlock.has(b.id));
const toneOf = l => /\bERROR\b|^error|panicked|FAILED|Error \d|^\s*✗|^zsh: command not found|^fatal:/.test(l) ? "t-err" : /\bWARN\b|^warning/.test(l) ? "t-warn"
  : /^test result: ok|found 0 vulnerabilities|^\s*✓|^ok —|^\s+Finished/.test(l) ? "t-ok" : / \.\.\. ignored$|^\s+(\||-->|=)|^\[.*exited/.test(l) ? "t-dim" : "";
const fmtDur = ms => ms < 1000 ? ms + "ms" : (ms / 1000).toFixed(1) + "s";
const DECOR = [{ re: /^error(\[E\d+\])?:/, label: "error", tone: "err" }, { re: /^warning:/, label: "warning", tone: "warn" }];   // §8.4 decoration rules (as from a manifest)

function buildRegex(q, cas, regex) {
  if (!q) return null;
  try { return new RegExp(regex ? q : q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "g" + (cas ? "" : "i")); } catch { return undefined; }
}
function computeMatches(p) {
  const S = p.S; S.matches = []; p.byLine = new Map(); p.byBlock = new Map();
  const re = S.open ? buildRegex(S.q, S.cas, S.regex) : null;
  S.err = re === undefined; if (!re) return;
  const add = (b, line, text) => {
    re.lastIndex = 0; let m;
    while ((m = re.exec(text))) {
      if (m[0] === "") { re.lastIndex++; continue; }
      const x = { g: S.matches.length, b: b.id, line, s: m.index, e: m.index + m[0].length };
      S.matches.push(x);
      const k = b.id + ":" + line; (p.byLine.get(k) || p.byLine.set(k, []).get(k)).push(x);
      p.byBlock.set(b.id, (p.byBlock.get(b.id) || 0) + 1);
    }
  };
  for (const b of p.blocks) {
    if (!passesFilter(p, b)) continue;
    if (S.scope !== "out") add(b, -1, b.cmd);
    if (S.scope !== "cmd") b.lines.forEach((l, i) => add(b, i, l));
  }
  if (S.cur >= S.matches.length) S.cur = S.matches.length - 1;
}
const LINK = /((?:src|tests|benches|internal)\/[\w/.-]+\.(?:rs|go|ts|tsx):\d+(?::\d+)?)|(https?:\/\/[^\s"]+)/g;
function linkify(text) {
  let out = "", last = 0, m; LINK.lastIndex = 0;
  while ((m = LINK.exec(text))) {
    out += esc(text.slice(last, m.index));
    out += m[1] ? `<span class="link" data-open="${esc(m[1])}" title="open in vim (§3)">${esc(m[1])}</span>` : `<span class="link" data-url="${esc(m[2])}">${esc(m[2])}</span>`;
    last = m.index + m[0].length;
  }
  return out + esc(text.slice(last));
}
// §14.4: search highlights win — lines with matches don't get links/decorations while searching
function hl(text, ms) {
  if (!ms) return linkify(text);
  let out = "", last = 0;
  for (const m of ms) { out += esc(text.slice(last, m.s)) + `<mark data-g="${m.g}"${m.g === -999 ? "" : ""}>${esc(text.slice(m.s, m.e))}</mark>`; last = m.e; }
  return out + esc(text.slice(last));
}
const lineHtml = (p, b, i, nums) => `<div class="ln ${toneOf(b.lines[i])}" data-i="${i}">${nums ? `<span class="lnum">${i + 1}</span>` : ""}${hl(b.lines[i], p.byLine.get(b.id + ":" + i))}</div>`;

function lfIndices(b) {
  const re = buildRegex(b.lf.q, false, true);
  if (!re) return { idx: re === null ? b.lines.map((_, i) => i) : [], bad: re === undefined, hits: 0 };
  const hits = []; b.lines.forEach((l, i) => { re.lastIndex = 0; if (re.test(l)) hits.push(i); });
  const set = new Set(); hits.forEach(i => { for (let k = i - b.lf.ctx; k <= i + b.lf.ctx; k++) if (k >= 0 && k < b.lines.length) set.add(k); });
  return { idx: [...set].sort((a, c) => a - c), bad: false, hits: hits.length };
}

function renderBlock(p, b) {
  const n = b.lines.length, mc = p.byBlock.get(b.id) || 0;
  let body = "";
  if (b.lf) {
    const { idx, bad, hits } = lfIndices(b);
    body += `<div class="lf" data-spec="§4 filter lines"><span class="dim">filter lines</span><input data-lf="${b.id}" value="${esc(b.lf.q)}" placeholder="text or regex…" spellcheck="false"${bad ? ' style="color:var(--err)"' : ""}>
      <span class="dim">context</span><span class="seg">${[0, 2, 5].map(c => `<button data-ctx="${c}" class="${b.lf.ctx === c ? "on" : ""}">±${c}</button>`).join("")}</span>
      <span class="dim">${b.lf.q ? `${hits} of ${n} lines` : `${n} lines`}</span><button class="tog" data-lfclose title="Close (Esc)">✕</button></div>`;
    if (!b.collapsed) {
      body += `<div class="out">`; let prev = -1;
      for (const i of idx) { if (prev >= 0 && i > prev + 1) body += `<div class="gap">··· ${i - prev - 1} lines</div>`; body += lineHtml(p, b, i, true); prev = i; }
      body += (idx.length ? "" : `<div class="gap">no matching lines</div>`) + `</div>`;
    }
  } else if (!b.collapsed && n) {
    body += `<div class="out">`;
    if (isFolded(p, b)) {
      let hidden = 0; for (let i = HEAD; i < n - TAIL; i++) hidden += (p.byLine.get(b.id + ":" + i) || []).length;
      for (let i = 0; i < HEAD; i++) body += lineHtml(p, b, i);
      body += `<div class="foldrow" data-expand>··· ${n - HEAD - TAIL} lines folded${hidden ? ` · <span class="mc">${hidden} matches inside</span>` : ""} · <u>show all</u> (⌘.) · ⌥⌘F filter lines</div>`;
      for (let i = n - TAIL; i < n; i++) body += lineHtml(p, b, i);
    } else for (let i = 0; i < n; i++) body += lineHtml(p, b, i);
    body += `</div>`;
  }
  if (b.plug) body += `<div class="bplug" data-spec="§8.1 block-action result"><div class="bplug-h"><span>⬡ ${esc(b.plug.name)} · ${esc(b.plug.label)}</span><button data-plugclose title="remove">✕</button></div><div class="pview">${rv(b.plug.view, { sparks: [], tables: [] })}</div></div>`;
  const deco = b.running ? [] : DECOR.map(d => [d, b.lines.filter(l => d.re.test(l)).length]).filter(([, c]) => c);
  const st = b.running ? `<span class="warn"><span class="spin">◐</span> running</span>` : `<span class="${b.exit ? "err" : "ok"}">${b.exit ? "✗" : "✓"} ${b.exit}</span>`;
  const plugActs = !b.running && b.json ? Object.values(PLUGINS).filter(d => d.kind === "block-action" && d.enabled && d.blockAction.when === "output_is_json")
    .map(d => `<button data-plug="${d.name}" title="from plugin: ${d.name}">⬡ ${esc(d.blockAction.label)}</button>`).join("") : "";
  return `<div class="block${b.exit ? " fail" : ""}${p.selected === b.id ? " sel" : ""}" data-b="${b.id}">
    <div class="bhead" data-b="${b.id}">${st}<span>${fmtDur(b.dur)}</span><span class="xm">${esc(b.cwd)}</span><span class="xm">${b.at}</span>${n ? `<span class="xm">${n} lines</span>` : ""}
      ${deco.map(([d, c]) => `<span class="badge t-${d.tone}" title="decoration rule (§8.4)">${c} ${d.label}${c > 1 ? "s" : ""}</span>`).join("")}
      ${mc ? `<span class="mcount">${mc} match${mc > 1 ? "es" : ""}</span>` : ""}<span class="cmdmini">${esc(b.cmd)}</span><span class="prog"></span>
      <span class="acts">${plugActs}${n ? `<button data-act="lines">filter lines</button><button data-act="fold">${b.collapsed ? "unfold" : "fold"}</button>` : ""}<button data-act="copy">copy</button>${b.running ? "" : `<button data-act="rerun">re-run</button>`}</span></div>
    <div class="bcmd">${hl(b.cmd, p.byLine.get(b.id + ":-1"))}</div>${b.collapsed && n ? `<div class="foldrow" data-unfold>folded · ${n} lines</div>` : ""}${body}</div>`;
}

function renderPane(p, opt = {}) {
  const list = p.blocksEl, ae = document.activeElement;
  const lfFocus = ae?.dataset?.lf ? { id: ae.dataset.lf, s: ae.selectionStart } : null;
  const st = list.scrollTop, atBottom = st + list.clientHeight >= list.scrollHeight - 40;
  computeMatches(p);
  const html = []; let run = 0;
  const flush = () => { if (run) html.push(`<div class="hidden-run" data-showall>··· ${run} block${run > 1 ? "s" : ""} hidden by ${p.S.only && p.S.q && p.S.open ? "search / " : ""}filter · <u>show</u></div>`); run = 0; };
  for (const b of p.blocks) { if (!isVisibleB(p, b)) { run++; continue; } flush(); html.push(renderBlock(p, b)); }
  flush();
  list.innerHTML = html.join("") || `<div class="empty">no blocks yet — try <b>help</b></div>`;
  list.querySelectorAll(`mark[data-g="${p.S.cur}"]`).forEach(m => m.classList.add("cur"));
  if (opt.bottom || (atBottom && !opt.keep)) list.scrollTop = list.scrollHeight; else list.scrollTop = st;
  if (lfFocus) { const i = list.querySelector(`input[data-lf="${lfFocus.id}"]`); if (i) { i.focus(); i.setSelectionRange(lfFocus.s, lfFocus.s); } }
  updateCount(p); updateGutter(p); updateSticky(p); syncHeader(p);
}
const scheduleRender = p => { if (p._raf) return; p._raf = requestAnimationFrame(() => { p._raf = 0; renderPane(p); }); };

function updateCount(p) {
  const S = p.S, c = p.findEl.querySelector(".count"), n = S.matches.length;
  p.findEl.querySelector(".fbox").classList.toggle("bad", S.err);
  c.innerHTML = S.err ? `<span class="err">invalid regex</span>` : !S.q ? "" : n ? `<b>${S.cur + 1 || "–"}</b> / ${n} in ${p.byBlock.size} block${p.byBlock.size > 1 ? "s" : ""}` : `<span class="dim">no matches</span>`;
  const shown = p.blocks.filter(b => isVisibleB(p, b)).length, filt = hasFilters(p) || (S.only && S.q);
  p.findEl.querySelector(".fsum").innerHTML = filt ? `showing ${shown} of ${p.blocks.length} blocks · <button data-clearf>clear</button>` : `${p.blocks.length} blocks`;
}
const hasFilters = p => p.F.status !== "all" || p.F.slow || p.F.cwd !== "all";
function clearFilters(p) { p.F = { status: "all", slow: false, cwd: "all" }; p.S.only = false; syncFilterUI(p); renderPane(p, { keep: true }); }
function syncFilterUI(p) {
  const f = p.findEl;
  f.querySelectorAll(".fstatus button").forEach(x => x.classList.toggle("on", x.dataset.v === p.F.status));
  f.querySelector(".fslow").classList.toggle("on", p.F.slow);
  ["cas", "regex", "only"].forEach(k => f.querySelector(`[data-t="${k}"]`).classList.toggle("on", p.S[k]));
  f.querySelectorAll(".sscope button").forEach(x => x.classList.toggle("on", x.dataset.s === p.S.scope));
  const cwds = [...new Set(p.blocks.map(b => b.cwd))];
  f.querySelector(".fcwd").innerHTML = `<option value="all">any directory</option>` + cwds.map(c => `<option${c === p.F.cwd ? " selected" : ""}>${esc(c)}</option>`).join("");
}
// pane header: remembered-filter chip (§4) + auto-fold toggle
function syncHeader(p) {
  if (p.kind !== "term") return;
  const fb = p.el.querySelector('[data-a="fold"]'); fb.textContent = p.autoFold ? "fold:auto" : "fold:off"; fb.classList.toggle("on", p.autoFold);
  const parts = [p.F.status === "fail" && "✗ failed", p.F.status === "ok" && "✓ ok", p.F.slow && "slow", p.F.cwd !== "all" && p.F.cwd].filter(Boolean);
  const hidden = p.blocks.filter(b => !passesFilter(p, b)).length, chip = p.el.querySelector(".fchip");
  chip.classList.toggle("show", !p.S.open && parts.length > 0);
  chip.innerHTML = `⌕ ${esc(parts.join(" · "))} · ${hidden} hidden <span class="x" data-clear title="clear filters">✕</span>`;
}

function updateGutter(p) {
  const list = p.blocksEl, g = p.gutterEl, H = list.clientHeight, total = list.scrollHeight;
  if (!H || total <= H) { g.innerHTML = ""; return; }
  const y = el => Math.round(el.offsetTop / total * H), ticks = [], seen = new Set();
  list.querySelectorAll(".block").forEach(el => ticks.push(`<div class="tick ${el.classList.contains("fail") ? "f" : "b"}" style="top:${y(el)}px" data-jump="${el.dataset.b}"></div>`));
  list.querySelectorAll("mark").forEach(m => { const pos = y(m.closest(".ln, .bcmd") || m); if (!seen.has(pos)) { seen.add(pos); ticks.push(`<div class="tick m" style="top:${pos}px" data-g="${m.dataset.g}"></div>`); } });
  list.querySelectorAll(".foldrow .mc").forEach(m => ticks.push(`<div class="tick m" style="top:${y(m.closest(".foldrow"))}px"></div>`));
  g.innerHTML = ticks.join("");
}
function updateSticky(p) {
  const list = p.blocksEl, top = list.scrollTop;
  list.querySelectorAll(".bhead.stuck").forEach(h => h.classList.remove("stuck"));
  for (const el of list.querySelectorAll(".block")) {
    if (el.offsetTop < top && el.offsetTop + el.offsetHeight > top) {   // the block crossing the top edge owns the pinned header
      if (top - el.offsetTop < 2) break;
      const h = el.querySelector(".bhead"), b = p.blocks.find(x => x.id === +el.dataset.b);
      h.classList.add("stuck");
      let first = null; for (const ln of el.querySelectorAll(".ln")) if (ln.offsetTop + ln.offsetHeight > top + h.offsetHeight) { first = ln; break; }
      if (first) h.querySelector(".prog").textContent = `line ${+first.dataset.i + 1} / ${b.lines.length}  ↑ top`;
      break;
    }
  }
}

/* ---- search bar (⌘F) ---- */
function openFind(p) { p.S.open = true; p.findEl.classList.add("open"); syncFilterUI(p); const q = p.findEl.querySelector(".q"); q.value = p.S.q; q.focus(); q.select(); renderPane(p, { keep: true }); }
function closeFind(p) { p.S.open = false; p.S.cur = -1; p.findEl.classList.remove("open"); renderPane(p, { keep: true }); p.ta.focus(); }
function gotoMatch(p, g) {
  const S = p.S; if (!S.matches.length) return;
  S.cur = (g + S.matches.length) % S.matches.length;
  const m = S.matches[S.cur], b = p.blocks.find(x => x.id === m.b);
  let structural = false;
  if (b.collapsed) { b.collapsed = false; structural = true; }
  if (isFolded(p, b) && m.line >= HEAD && m.line < b.lines.length - TAIL && !b.lf) { b.fold = false; structural = true; }
  if (b.lf && m.line >= 0 && !lfIndices(b).idx.includes(m.line)) { b.lf = null; structural = true; }
  if (structural) renderPane(p, { keep: true });
  else { p.blocksEl.querySelectorAll("mark.cur").forEach(x => x.classList.remove("cur")); p.blocksEl.querySelector(`mark[data-g="${S.cur}"]`)?.classList.add("cur"); updateCount(p); }
  const el = p.blocksEl.querySelector(`mark[data-g="${S.cur}"]`);
  if (el) { const r = el.getBoundingClientRect(), lr = p.blocksEl.getBoundingClientRect(); p.blocksEl.scrollTop += r.top - lr.top - lr.height / 2; updateSticky(p); }
}
function toggleSearchOpt(p, k) { p.S[k] = !p.S[k]; p.S.cur = -1; syncFilterUI(p); renderPane(p, { keep: true }); if (p.S.matches.length && k !== "only") gotoMatch(p, 0); }
function wireFind(p) {
  const f = p.findEl, q = f.querySelector(".q"); let t;
  q.addEventListener("input", () => { p.S.q = q.value; p.S.cur = -1; clearTimeout(t); t = setTimeout(() => { renderPane(p, { keep: true }); if (p.S.matches.length) gotoMatch(p, 0); }, 90); });
  q.addEventListener("keydown", e => { if (e.key === "Enter") { e.preventDefault(); gotoMatch(p, p.S.cur + (e.shiftKey ? -1 : 1)); } });
  f.addEventListener("click", e => {
    const x = e.target.closest("button"); if (!x) return;
    if (x.dataset.t) toggleSearchOpt(p, x.dataset.t);
    else if (x.dataset.s) { p.S.scope = x.dataset.s; p.S.cur = -1; syncFilterUI(p); renderPane(p, { keep: true }); }
    else if (x.dataset.nav) gotoMatch(p, p.S.cur + +x.dataset.nav);
    else if (x.dataset.fclose != null) closeFind(p);
    else if (x.dataset.v) { p.F.status = x.dataset.v; syncFilterUI(p); renderPane(p, { keep: true }); }
    else if (x.classList.contains("fslow")) { p.F.slow = !p.F.slow; syncFilterUI(p); renderPane(p, { keep: true }); }
    else if (x.dataset.clearf != null) clearFilters(p);
  });
  f.querySelector(".fcwd").addEventListener("change", e => { p.F.cwd = e.target.value; renderPane(p, { keep: true }); });
}

/* ---- list interactions ---- */
function selectBlock(p, target, scroll) {     // target: block id, block element (from demo-03 editor code) or null
  const id = target == null ? null : typeof target === "number" ? target : +target.dataset.b;
  p.selected = id;
  p.blocksEl.querySelectorAll(".block.sel").forEach(x => x.classList.remove("sel"));
  const el = id && p.blocksEl.querySelector(`.block[data-b="${id}"]`);
  if (el) { el.classList.add("sel"); if (scroll) p.blocksEl.scrollTop = el.offsetTop - 4; p.el.focus({ preventScroll: true }); }
  else p.ta.focus();
}
function lineFilter(p, b) {
  if (!b) return;
  b.lf = b.lf || { q: "", ctx: 0 }; b.collapsed = false;
  renderPane(p, { keep: true });
  const el = p.blocksEl.querySelector(`.block[data-b="${b.id}"]`); if (el) p.blocksEl.scrollTop = el.offsetTop - 4;
  p.blocksEl.querySelector(`input[data-lf="${b.id}"]`)?.focus();
}
function currentBlock(p, minLines = 1) {
  const stuck = p.blocksEl.querySelector(".bhead.stuck")?.dataset.b;
  return p.blocks.find(x => x.id === p.selected) || p.blocks.find(x => x.id === +stuck) || [...p.blocks].reverse().find(x => x.lines.length >= minLines);
}
function toggleAutoFold(p) { p.autoFold = !p.autoFold; p.blocks.forEach(b => b.fold = null); renderPane(p, { keep: true }); toast(`auto-fold long output: <b>${p.autoFold ? "on" : "off"}</b> for this pane`); }
function foldCurrent(p) {
  const b = currentBlock(p); if (!b) return;
  if (canFold(b)) b.fold = !isFolded(p, b); else b.collapsed = !b.collapsed;
  renderPane(p, { keep: true });
  const el = p.blocksEl.querySelector(`.block[data-b="${b.id}"]`); if (el && el.offsetTop < p.blocksEl.scrollTop) p.blocksEl.scrollTop = el.offsetTop - 4;
}
function openInVim(p, ref) {
  const [path, l, c] = ref.split(":");
  const cmd = c ? `vim "+call cursor(${l}, ${c})" ${path}` : `vim +${l} ${path}`;
  if (p.running) return toast("this pane is busy — the real app would ask or open a split");
  execute(p, cmd);
}
function wireList(p) {
  const list = p.blocksEl;
  list.addEventListener("click", e => {
    const t = e.target, bel = t.closest(".block"), b = bel && p.blocks.find(x => x.id === +bel.dataset.b);
    if (t.closest("[data-showall]")) return clearFilters(p);
    if (t.dataset.open) return openInVim(p, t.dataset.open);
    if (t.dataset.url) return toast(`opens ${esc(t.dataset.url)} in your browser`);
    if (!b) return;
    if (t.closest("[data-expand]")) { b.fold = false; return renderPane(p, { keep: true }); }
    if (t.closest("[data-unfold]")) { b.collapsed = false; return renderPane(p, { keep: true }); }
    if (t.dataset.ctx) { b.lf.ctx = +t.dataset.ctx; return renderPane(p, { keep: true }); }
    if (t.closest("[data-lfclose]")) { b.lf = null; return renderPane(p, { keep: true }); }
    if (t.closest("[data-plugclose]")) { b.plug = null; return renderPane(p, { keep: true }); }
    if (t.dataset.plug) return invokeBlockAction(PLUGINS[t.dataset.plug], b);
    const act = t.dataset.act;
    if (act === "fold") { b.collapsed = !b.collapsed; return renderPane(p, { keep: true }); }
    if (act === "lines") return lineFilter(p, b);
    if (act === "copy") { navigator.clipboard?.writeText(b.lines.join("\n")); return toast("output copied"); }
    if (act === "rerun") return execute(p, b.cmd);
    const h = t.closest(".bhead");
    if (h) { if (h.classList.contains("stuck")) p.blocksEl.scrollTop = bel.offsetTop - 4; selectBlock(p, b.id); }
  });
  list.addEventListener("input", e => {
    const id = e.target.dataset.lf; if (!id) return;
    p.blocks.find(x => x.id === +id).lf.q = e.target.value;
    clearTimeout(p._lfT); p._lfT = setTimeout(() => renderPane(p, { keep: true }), 80);
  });
  list.addEventListener("scroll", () => { cancelAnimationFrame(p._sraf); p._sraf = requestAnimationFrame(() => updateSticky(p)); });
  list.addEventListener("mouseup", e => { if (!e.target.closest(".bhead, button, input, .link, .lf, .bplug") && getSelection().isCollapsed && !p.selected) p.ta.focus(); });
  p.gutterEl.addEventListener("click", e => {
    const t = e.target;
    if (t.dataset.g) gotoMatch(p, +t.dataset.g);
    else if (t.dataset.jump) { const el = list.querySelector(`.block[data-b="${t.dataset.jump}"]`); list.scrollTop = el.offsetTop - 4; }
  });
}
function onBlockKey(p, e) {
  if (e.target !== p.el || !p.selected) return;
  const vis = p.blocks.filter(b => isVisibleB(p, b)), i = vis.findIndex(b => b.id === p.selected), b = vis[i];
  if (e.key === "ArrowUp") { e.preventDefault(); if (i > 0) selectBlock(p, vis[i - 1].id, true); }
  else if (e.key === "ArrowDown") { e.preventDefault(); if (i < vis.length - 1) selectBlock(p, vis[i + 1].id, true); else selectBlock(p, null); }
  else if (e.key === "Enter" && b) execute(p, b.cmd);
  else if (e.key === " " && b) { e.preventDefault(); b.collapsed = !b.collapsed; renderPane(p, { keep: true }); }
  else if (e.key === "c" && e.metaKey && b) { navigator.clipboard?.writeText(b.lines.join("\n")); toast("output copied"); }
}

/* ---- running commands: output streams into the block model ---- */
function appendOut(b, chunk) {
  const text = stripHtml(String(chunk)); if (text === "") return;
  b.lines.push(...text.replace(/\n$/, "").split("\n"));
}
async function execute(p, cmd) {
  if (p.running) { toast("Block still running — Ctrl+C to interrupt"); return; }
  if (cmd.trim() === "clear") { p.blocks = []; p.selected = null; renderPane(p); return; }
  if (cmd.trim()) { const i = history.indexOf(cmd); if (i >= 0) history.splice(i, 1); history.push(cmd); }
  const b = newBlock(p, cmd); b.running = true; p.blocks.push(b);
  p.running = b; p.interrupted = false; renderEditor(p); renderPane(p, { bottom: true });
  const t0 = performance.now(), timer = setInterval(() => { b.dur = Math.round(performance.now() - t0); scheduleRender(p); }, 250);
  const gen = run(p, cmd); let r;
  while (!(r = await gen.next()).done) { appendOut(b, r.value); scheduleRender(p); }
  clearInterval(timer);
  b.dur = Math.round(performance.now() - t0); b.exit = p.interrupted ? 130 : (r.value ?? 0); b.running = false;
  if (p.interrupted) b.lines.push("^C");
  const txt = b.lines.join("\n");
  if (/^\s*[\[{]/.test(txt)) { try { JSON.parse(txt); b.json = true; } catch {} }
  p.running = null; updateCtx(p); renderEditor(p); syncFilterUI(p); renderPane(p); redrawWidgets(); broadcastContext();
}
// history for the first terminal (from demo 05) so search / fold / filters have something to chew on
function seedHistory(p) {
  const H = [
    ["kubectl logs api-7d9f8-x2kq --since=1h", "~/code/api", 0, 1240, "11:41", kubeLogs()],
    ["make deploy", "~/code/api", 2, 22700, "11:48", MAKE_DEPLOY],
    ["cd ~/code/web && npm install", "~/code/api", 0, 14200, "13:39", npmInstall()],
    ["cd ~/code/tblocked", "~/code/web", 0, 3, "13:41", []],
    ["git log --oneline -40", "~/code/tblocked", 0, 84, "13:42", gitLog()],
    ["cargo build", "~/code/tblocked", 101, 4120, "13:50", CARGO_BUILD],
    ["cargo test", "~/code/tblocked", 0, 8410, "13:55", cargoTest()],
    ["curl -s localhost:8080/api/users", "~/code/tblocked", 0, 46, "14:02", JSON.stringify(USERS, null, 2).split("\n")],
  ];
  p.blocks = H.map(([cmd, cwd, exit, dur, at, lines]) => Object.assign(newBlock(p, cmd), { cwd, exit, dur, at, lines: [...lines], json: lines[0] === "[" }));
  p.cwd = "~/code/tblocked"; updateCtx(p); syncFilterUI(p);
}

/* =================================================================== ⌘F in non-terminal panes (§14.3) */
const findRoot = p => p.body.querySelector(p.kind === "manager" ? ".mbody" : p.kind === "plugin" ? ".pview" : ".wbody");
function openPaneFind(p) {
  let bar = p.body.querySelector(".pfind");
  if (!bar) {
    bar = document.createElement("div"); bar.className = "find pfind"; bar.dataset.spec = "§14.3 ⌘F in this pane";
    const what = p.kind === "manager" ? "the active tab (source, plugin.toml, protocol…)" : "this pane";
    bar.innerHTML = `<div class="frow"><div class="fbox"><span class="dim">⌕</span><input placeholder="search ${what}" spellcheck="false" autocomplete="off"></div>
      <span class="count"></span><button class="tog" data-pf="-1" title="Previous (⇧↩)">↑</button><button class="tog" data-pf="1" title="Next (↩)">↓</button><button class="tog" data-pf="close" title="Close (Esc)">✕</button></div>`;
    p.body.prepend(bar);
    const i = bar.querySelector("input");
    i.addEventListener("input", () => { p.find.q = i.value; p.find.cur = 0; applyFind(p, true); });
    i.addEventListener("keydown", e => { if (e.key === "Enter") { e.preventDefault(); stepPaneFind(p, e.shiftKey ? -1 : 1); } });
    bar.addEventListener("click", e => { const v = e.target.dataset.pf; if (v === "close") closePaneFind(p); else if (v) stepPaneFind(p, +v); });
  }
  p.find = p.find || { q: "", cur: 0, n: 0 }; p.find.open = true; bar.classList.add("open");
  const i = bar.querySelector("input"); i.value = p.find.q; i.focus(); i.select(); applyFind(p, true);
}
function closePaneFind(p) { p.find.open = false; p.body.querySelector(".pfind").classList.remove("open"); applyFind(p); p.el.focus(); }
function stepPaneFind(p, d) { if (!p.find?.n) return; p.find.cur = (p.find.cur + d + p.find.n) % p.find.n; applyFind(p, true); }
function applyFind(p, scroll) {
  const root = findRoot(p); if (!root) return;
  root.querySelectorAll("mark.pf").forEach(m => m.replaceWith(document.createTextNode(m.textContent))); root.normalize();
  const f = p.find, cnt = p.body.querySelector(".pfind .count");
  if (!f?.open || !f.q) { if (cnt) cnt.textContent = ""; if (f) f.n = 0; return; }
  const ql = f.q.toLowerCase(), nodes = [], w = document.createTreeWalker(root, NodeFilter.SHOW_TEXT); let n;
  while ((n = w.nextNode())) if (n.nodeValue.toLowerCase().includes(ql)) nodes.push(n);
  let k = 0;
  for (const node of nodes) {
    let cur = node, idx;
    while ((idx = cur.nodeValue.toLowerCase().indexOf(ql)) >= 0) {
      const mid = cur.splitText(idx), after = mid.splitText(f.q.length), m = document.createElement("mark");
      m.className = "pf"; mid.replaceWith(m); m.appendChild(mid); cur = after; k++;
    }
  }
  f.n = k; if (f.cur >= k) f.cur = 0;
  const marks = root.querySelectorAll("mark.pf"); marks[f.cur]?.classList.add("cur");
  if (scroll && marks[f.cur]) marks[f.cur].scrollIntoView({ block: "center" });
  cnt.innerHTML = k ? `<b>${f.cur + 1}</b> / ${k}` : `<span class="dim">no matches</span>`;
}

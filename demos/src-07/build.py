#!/usr/bin/env python3
"""Assemble demos/07-tblocked.html from archived demo 03/05 sections + the 07 parts in this folder.
Usage: python3 demos/src-07/build.py demos   (edit the parts here, not the generated HTML)"""
import re, sys, pathlib
here = pathlib.Path(__file__).parent
demos = pathlib.Path(sys.argv[1])
d03 = (demos / "archive" / "03-plugins.html").read_text().split("\n")
d05 = (demos / "archive" / "05-blocks.html").read_text()
L = lambda a, b: "\n".join(d03[a - 1:b])           # 1-based inclusive line range of demo 03

def find(lines, pred, start=0):
    for i in range(start, len(lines)):
        if pred(lines[i]): return i
    raise SystemExit("marker not found")

i_style = find(d03, lambda l: l == "<style>")
i_style_end = find(d03, lambda l: l == "</style>")
i_drawer = find(d03, lambda l: l.startswith('<aside class="drawer glass" id="drawer">'))
i_drawer_end = find(d03, lambda l: l == "</aside>", i_drawer)
i_src = find(d03, lambda l: l.startswith("<!-- ====="))
i_script = find(d03, lambda l: l == "<script>", i_src)
mark = lambda name: find(d03, lambda l: l.startswith("/* ====") and name in l) + 1   # 1-based
m_theme, m_shell, m_panes = mark(" theme */"), mark(" fake shell */"), mark(" panes */")
m_editor, m_layout, m_nav = mark(" input editor */"), mark(" layout tree */"), mark(" navigation */")
m_widgets, m_host, m_boot = mark(" widgets */"), mark(" plugins: host */"), mark(" boot */")

shell = L(m_shell, find(d03, lambda l: l.startswith("/* full-screen"), m_shell)).replace("async function* run(pane, cmdline)", "async function* run03(pane, cmdline)")
assert "run03" in shell
gen = d05[d05.index("/* ============================================================ fake history */"):d05.index("let bid = 0;")]

term = (here / "b-term.js").read_text()
# make src/term.rs line 42 col 9 be `grid.resize(...)` (the link in the failing cargo build)
term = term.replace("use std::io;\n", "use std::io;\nuse std::time::Instant;\n", 1).replace("    pub grid: Grid,\n}", "    pub grid: Grid,\n    pub started: Instant,\n}", 1)
tl = term[term.index("const TERM_RS = `"):].split("`")[1].split("\n")
assert tl[41].strip() == "grid.resize(cols, rows);" and tl[41].index("g") == 8, tl[41]

# --- fixes applied to the reused demo-03 layout code ---
layout = L(m_layout, m_nav - 1)
fixes = [
    # remember which pane a new pane was split from
    ("  const lf = findLeaf(tab.root, pane), par = findParent(tab.root, lf), nl = leaf(np);",
     "  const lf = findLeaf(tab.root, pane), par = findParent(tab.root, lf), nl = leaf(np);\n  np.splitFrom = pane;"),
    # closing a pane gives its space back to the pane it was split from (else the neighbour before it, else after)
    ("  const i = par.children.indexOf(lf); par.children.splice(i, 1); par.sizes.splice(i, 1);",
     "  const i = par.children.indexOf(lf), freed = par.sizes[i];\n  par.children.splice(i, 1); par.sizes.splice(i, 1);\n"
     "  let j = par.children.findIndex(c => leaves(c).includes(p.splitFrom));\n  if (j < 0) j = Math.max(0, i - 1);\n  par.sizes[j] += freed;"),
]
for a, b in fixes:
    assert a in layout, a
    layout = layout.replace(a, b, 1)

body = (here / "body.html").read_text()
body = body.replace("<!--THEME_DRAWER-->", "\n".join(d03[i_drawer:i_drawer_end + 1]))
body = body.replace("<!--PLUGIN_SOURCES-->", "\n".join(d03[i_src:i_script]))

head = "\n".join(d03[:i_style]).replace("<title>tblocked — demo 03</title>", "<title>tblocked — demo 07 (integrated)</title>")
out = "\n".join([
    head, "<style>", "\n".join(d03[i_style + 1:i_style_end]), (here / "new.css").read_text(), "</style>", "</head>",
    body, "<script>",
    (here / "a-core.js").read_text(),
    L(m_theme, m_shell - 1),
    shell, gen,
    term,
    L(m_editor, m_layout - 1),
    layout,
    (here / "c-app.js").read_text(),
    L(m_widgets, m_host - 1),
    L(m_host, m_boot - 1),
    (here / "d-boot.js").read_text(),
    "</script>", "</body>", "</html>", ""])
(demos / "07-tblocked.html").write_text(out)
print("wrote", demos / "07-tblocked.html", len(out.split("\n")), "lines")

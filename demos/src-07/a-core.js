/* =====================================================================
   tblocked — demo 07 (integrated). Built from demos 03 (app, plugins, widgets, theme),
   05 (blocks engine), 06 (layouts, palette) + FEATURES.md §14 interaction model.
   The JS is throwaway: read it for behavior, not architecture.
   ===================================================================== */
const $ = s => document.querySelector(s);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const esc = s => String(s).replace(/[&<>"]/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
function toast(m, ms = 2600) {
  const t = $("#toast"); t.innerHTML = m; t.classList.add("show"); t.classList.toggle("has-btn", !!t.querySelector("button"));
  clearTimeout(t._h); t._h = setTimeout(() => t.classList.remove("show", "has-btn"), ms);
}
let seed = 7; const rnd = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const pick = a => a[Math.floor(rnd() * a.length)];
const hex = n => Array.from({ length: n }, () => "0123456789abcdef"[Math.floor(rnd() * 16)]).join("");
const stripHtml = h => h.replace(/<[^>]*>/g, "").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&");

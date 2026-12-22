// The moving parts every page is built from: springs, sliders, tabs, hearts, shelves, switches, and the colour of a
// cover. The values are the Mac app's (player/ui/src/theme.rs and fx.rs), which took them from animate-ui's slider and
// tabs and React Bits' PulseHeart. Loaded before app.js; nothing here knows about songs or the server.
"use strict";

// ---------- tiny DOM helper ----------
function h(tag, attrs = {}, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "text") el.textContent = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const kid of kids.flat()) if (kid != null && kid !== false) el.append(kid.nodeType ? kid : document.createTextNode(String(kid)));
  return el;
}
const icon = (name) => h("i", { class: `ph ph-${name}`, "aria-hidden": "true" });
const ficon = (name) => h("i", { class: `ph fill ph-${name}`, "aria-hidden": "true" });
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const OUT = "cubic-bezier(.33, 1, .68, 1)", SHEET = "cubic-bezier(.32, .72, 0, 1)";  // ease-out cubic; a sheet's slide
const clamp = (x, lo = 0, hi = 1) => Math.min(hi, Math.max(lo, x));

// Where focus goes in something that just opened: its first button for someone on the keyboard; the thing itself after a press,
// so no ring appears round a button nobody chose.
let byKeys = false;
document.addEventListener("keydown", (e) => { if (!e.metaKey && !e.ctrlKey && !e.altKey) byKeys = true; }, true);
document.addEventListener("pointerdown", () => { byKeys = false; }, true);
function focusIn(el, button) {
  if (byKeys) return button.focus();
  el.tabIndex = -1;
  el.focus({ preventScroll: true });
}

// What lies over the whole page (the full-screen player, a dialog, the story) keeps the keyboard and screen readers inside
// it: hold(el) when it opens, release(el) when it closes; the last one opened is on top. Not the `inert` attribute: in
// Chrome an element animated from script while an ancestor's `inert` changes can stay dead to the mouse for good
// (measured 2026-12-21 on 153: 6 of 108 page changes after closing the full-screen player).
const HELD = [];
const heldPage = () => document.querySelector("#app");
function hold(el) { HELD.push(el); heldPage().setAttribute("aria-hidden", "true"); }
function release(el) {
  const k = HELD.lastIndexOf(el);
  if (k >= 0) HELD.splice(k, 1);
  if (!HELD.length) heldPage().removeAttribute("aria-hidden");
}
document.addEventListener("focusin", (e) => { if (HELD.length && heldPage().contains(e.target)) focusIn(HELD.at(-1), HELD.at(-1).querySelector("button")); });
document.addEventListener("keydown", (e) => {
  const top = HELD.at(-1);
  if (e.key !== "Tab" || !top || e.target.closest("#menu, #toast, #play-prompt")) return;
  const all = [...top.querySelectorAll("button, a[href], input, select, textarea, summary, [tabindex='0']")].filter((n) => !n.disabled && n.tabIndex >= 0 && (!n.checkVisibility || n.checkVisibility({ visibilityProperty: true })));
  if (!all.length) return;
  const k = all.indexOf(document.activeElement);  // every step is ours: Safari's own Tab skips buttons and would leave
  e.preventDefault();
  all[(k + (e.shiftKey ? (k < 0 ? 0 : -1) : 1) + all.length) % all.length].focus();
});

// ---------- springs ----------
// A damped spring (mass 1), stepped in small slices so a dropped frame never throws it off.
class Spring {
  constructor(x, k, c) { Object.assign(this, { x, to: x, v: 0, k, c }); }
  snap(x) { this.x = this.to = x; this.v = 0; }
  moving(eps) { return Math.abs(this.x - this.to) > eps || Math.abs(this.v) > eps * 10; }
  step(dt, eps) {
    if (calm.matches) { this.snap(this.to); return false; }
    for (let left = Math.min(dt, 0.064); left > 0; left -= 1 / 240) {
      const s = Math.min(left, 1 / 240);
      this.v += (-this.k * (this.x - this.to) - this.c * this.v) * s;
      this.x += this.v * s;
    }
    if (this.moving(eps)) return true;
    this.snap(this.to);
    return false;
  }
}
// One clock for everything that moves: `fn(dt)` runs each frame until it returns false.
const moving = new Set();
let movedAt = 0;
function move(fn) {
  if (!moving.size) { movedAt = performance.now(); requestAnimationFrame(frame); }
  moving.add(fn);
}
function frame(now) {
  const dt = clamp((now - movedAt) / 1000, 1 / 240, 0.064);
  movedAt = now;
  for (const fn of [...moving]) if (!fn(dt)) moving.delete(fn);
  if (moving.size) requestAnimationFrame(frame);
}

// ---------- slider (animate-ui) ----------
// Dresses a real <input type=range>, which keeps the keyboard, touch and screen reader working. The thumb is 16 px, 19
// while held, and stretches up to 3/16 along the track as it is thrown; a press on the track glides it there and a drag
// follows the pointer exactly. quiet: the thumb shows only under the pointer (the seek bar).
const THUMB = 16, THUMB_HELD = 19, STRETCH = 3 / 16;
function slider(input, quiet = false) {
  const fill = h("i", { class: "sl-fill" }), thumb = h("i", { class: "sl-thumb" });
  const box = h("span", { class: `sl${quiet ? " quiet" : ""}` }, h("i", { class: "sl-track" }, fill), thumb);
  input.before(box);
  box.append(input);
  const own = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const share = () => { const lo = Number(input.min || 0), hi = Number(input.max || 100); return clamp((own.get.call(input) - lo) / (hi - lo || 1)); };
  const pos = new Spring(share(), 400, 32), stretch = new Spring(0, 400, 32), size = new Spring(THUMB, 400, 32), near = new Spring(quiet ? 0 : 1, 900, 60);
  let w = 0, held = false, pressed = false;
  function paint() {
    const cx = THUMB / 2 + pos.x * (w - THUMB), end = quiet ? pos.x * w + (cx - pos.x * w) * near.x : cx;
    const d = size.x * (quiet ? 0.75 + 0.25 * near.x : 1);
    fill.style.transform = `translateX(${(end - w).toFixed(2)}px)`;
    thumb.style.transform = `translate(${(cx - THUMB / 2).toFixed(2)}px, -50%) scale(${((d / THUMB) * (1 + Math.max(0, stretch.x))).toFixed(4)}, ${(d / THUMB).toFixed(4)})`;
  }
  function run(dt) {
    let on = pos.step(dt, 0.0005);
    if (!on) stretch.to = 0;
    on = stretch.step(dt, 0.001) || on;
    on = size.step(dt, 0.01) || on;
    on = near.step(dt, 0.005) || on;
    paint();
    return on;
  }
  function follow() {  // the value changed: by hand (press, drag, keys) or by the player
    const x = share(), far = Math.abs(x - pos.x) * w;
    if (pressed) { pressed = false; pos.to = x; stretch.to = far > THUMB ? STRETCH : 0; }
    else if (held) { pos.snap(x); stretch.to = Math.min(far / THUMB, 1) * STRETCH; paint(); }  // under the pointer in this very frame
    else if (Math.abs(x - pos.x) < 0.02 && !pos.moving(0.002)) { pos.snap(x); if (!moving.has(run)) paint(); return; }
    else pos.to = x;
    move(run);
  }
  const hover = (on) => { if (quiet) { near.to = on || held || input.matches(":focus-visible") ? 1 : 0; move(run); } };
  const drop = () => { if (!held) return; held = pressed = false; size.to = THUMB; stretch.to = 0; box.classList.remove("held"); hover(box.matches(":hover")); move(run); };
  input.addEventListener("pointerdown", (e) => { if (e.button) return; held = pressed = true; size.to = THUMB_HELD; box.classList.add("held"); hover(true); move(run); });
  for (const ev of ["pointerup", "pointercancel"]) window.addEventListener(ev, drop);
  input.addEventListener("input", follow);
  input.addEventListener("focus", () => hover(true));
  input.addEventListener("blur", () => hover(box.matches(":hover")));
  box.addEventListener("pointerenter", () => hover(true));
  box.addEventListener("pointerleave", () => hover(false));
  Object.defineProperty(input, "value", { configurable: true, get: () => own.get.call(input), set(v) { own.set.call(input, v); if (!held) follow(); } });
  new ResizeObserver(([e]) => { w = e.contentRect.width; paint(); }).observe(box);
  return box;
}

// ---------- tabs (animate-ui: the highlight slides on a 300/30 spring) ----------
// options: [id, label, href?]. sel may be null (no highlight). look: "chips" (white on the chosen one) or "seg" (a
// segmented control). key: a redrawn page's tabs carry on from where the last ones with this key stood.
const TAB_WAS = new Map();
function tabs(options, sel, pick, { look = "chips", key = "", label = "" } = {}) {
  const nav = !!options[0][2];
  const cell = ([id, text, href]) => h(nav ? "a" : "button", { ...(nav ? { href } : { type: "button", role: "tab" }), class: "tab", "data-tab": id, onclick: nav ? null : () => pick(id), text });
  const cells = options.map(cell);
  // The same words in the highlight's colour, cut to the highlight: they change colour exactly where it passes.
  const lit = h("span", { class: "tab-lit", "aria-hidden": "true" }, options.map(([, text]) => h("i", { "data-label": text })));
  const inner = h("div", { class: "tabs-in" }, cells, lit);
  const el = h(nav ? "nav" : "div", { class: `tabs ${look}`, role: nav ? null : "tablist", "aria-label": label || null }, inner);
  const x = new Spring(0, 300, 30), w = new Spring(0, 300, 30);
  let placed = false;
  const paint = () => {
    lit.style.clipPath = `inset(0 ${(inner.offsetWidth - x.x - w.x).toFixed(2)}px 0 ${x.x.toFixed(2)}px round var(--tab-r))`;
    if (key) TAB_WAS.set(key, [x.x, w.x]);
  };
  const run = (dt) => { const a = x.step(dt, 0.05), b = w.step(dt, 0.05); paint(); return a || b; };
  function aim() {
    const c = cells.find((n) => n.dataset.tab === String(sel));
    lit.hidden = !c;
    if (!c || !c.offsetWidth) { placed = false; return; }
    const was = key && TAB_WAS.get(key);
    if (!placed && was) { x.snap(was[0]); w.snap(was[1]); placed = true; }
    if (el.scrollWidth > el.clientWidth) el.scrollLeft = c.offsetLeft + c.offsetWidth / 2 - el.clientWidth / 2;  // more tabs than fit: the chosen one shows
    if (!placed) { x.snap(c.offsetLeft); w.snap(c.offsetWidth); placed = true; paint(); return; }
    x.to = c.offsetLeft; w.to = c.offsetWidth;
    move(run);
  }
  el.select = (id) => {
    sel = id;
    for (const c of cells) {
      const on = c.dataset.tab === String(id);
      c.classList.toggle("on", on);
      if (nav) { if (on) c.setAttribute("aria-current", "page"); else c.removeAttribute("aria-current"); }
      else { c.setAttribute("aria-selected", String(on)); c.tabIndex = on || (id == null && c === cells[0]) ? 0 : -1; }
    }
    if (el.isConnected) aim();
  };
  if (!nav) el.addEventListener("keydown", (e) => {
    const step = { ArrowLeft: -1, ArrowRight: 1 }[e.key], at = cells.indexOf(document.activeElement);
    if (!step || at < 0) return;
    e.preventDefault();
    const to = cells[(at + step + cells.length) % cells.length];
    to.focus();
    to.click();
  });
  new ResizeObserver(aim).observe(inner);
  el.select(sel);
  return el;
}

// ---------- heart (React Bits' PulseHeart) ----------
// 560 ms: it shrinks to 30% over the first 40%, changes colour at the smallest, then springs out past full size.
const HEART = 560, HEART_DOT = 0.3, HEART_OUT = 0.4, HEART_OVER = 1.7;
function heartScale(t) {
  const k = (t - HEART_OUT) / (1 - HEART_OUT) - 1;
  const swell = t < HEART_OUT ? 1 - (1 - t / HEART_OUT) ** 3 : 1 - (1 + (HEART_OVER + 1) * k ** 3 + HEART_OVER * k * k);
  return 1 - (1 - HEART_DOT) * swell;
}
const HEART_FRAMES = Array.from({ length: 41 }, (_, i) => ({ transform: `scale(${heartScale(i / 40).toFixed(4)})` }));
// Shows `on` on a heart button: at once, or with the pulse when `pulse` is set.
function setHeart(b, on, pulse = false) {
  const show = () => {
    b.classList.toggle("on", on);
    b.setAttribute("aria-pressed", String(on));
    b.title = on ? "Remove like" : "Like";
    b.firstElementChild.classList.toggle("fill", on);
  };
  clearTimeout(b.swap);
  if (!pulse || calm.matches || !b.isConnected) return show();
  b.firstElementChild.animate(HEART_FRAMES, HEART);
  b.swap = setTimeout(show, HEART * HEART_OUT);
}

// ---------- small moving pieces ----------
const bars = () => h("span", { class: "bars", "aria-hidden": "true" }, [0, 1, 2, 3].map(() => h("i")));
// Play that turns into Pause: both glyphs are there, and .playing on the button (or above it) swaps them.
const playGlyph = () => h("span", { class: "pp", "aria-hidden": "true" }, ficon("play"), ficon("pause"));
function toggle(on, label, change) {  // a switch; change(next) may return a promise of false to say it did not happen
  const b = h("button", { type: "button", class: "sw", role: "switch", "aria-checked": String(!!on), "aria-label": label, onclick: async (e) => {
    e.stopPropagation();
    const next = b.getAttribute("aria-checked") !== "true";
    b.setAttribute("aria-checked", String(next));
    if (await change(next) === false) b.setAttribute("aria-checked", String(!next));
  } }, h("i"));
  return b;
}

// ---------- shelf: a row that scrolls sideways ----------
// Trackpad, touch and Shift + wheel are the browser's own; the round arrows glide it by whole cards on a 170/26 spring.
function pageTo(x, view, pitch, max, dir) {
  const per = Math.max(1, Math.floor(view / pitch));
  return clamp((Math.round(x / pitch) + dir * per) * pitch, 0, max);
}
function carousel(cards, cls = "") {
  const row = h("div", { class: "row" }, cards), x = new Spring(0, 170, 26);
  const max = () => row.scrollWidth - row.clientWidth;
  const run = (dt) => { const on = x.step(dt, 0.1); row.scrollLeft = x.x; return on; };
  const glide = (dir) => {
    const two = row.children, pitch = two.length > 1 ? two[1].offsetLeft - two[0].offsetLeft : row.clientWidth;
    if (!moving.has(run)) x.snap(row.scrollLeft);
    x.to = pageTo(moving.has(run) ? x.to : row.scrollLeft, row.clientWidth, pitch, max(), dir);
    move(run);
  };
  const arrow = (dir, name, words) => h("button", { type: "button", class: `car-go ${dir < 0 ? "l" : "r"}`, tabindex: -1, "aria-hidden": "true", title: words, onclick: () => glide(dir) }, icon(name));
  const box = h("div", { class: `car ${cls}` }, row, arrow(-1, "caret-left", "Back"), arrow(1, "caret-right", "More"));
  const edges = () => {
    const left = row.scrollLeft, right = max() - left;
    box.classList.toggle("can-l", left > 1);
    box.classList.toggle("can-r", right > 1);
    row.style.setProperty("--fl", `${clamp(left, 0, 44)}px`);
    row.style.setProperty("--fr", `${clamp(right, 0, 44)}px`);
  };
  row.addEventListener("scroll", edges, { passive: true });
  for (const ev of ["wheel", "touchstart"]) row.addEventListener(ev, () => moving.delete(run), { passive: true });
  new ResizeObserver(edges).observe(row);
  return box;
}

// ---------- the colour of a cover ----------
// One lively colour for a page's header: the cover's main hue, bright enough to read as that colour and dark enough for
// white text. null for a grey cover. Same steps as the Mac app's tint.rs.
function toHsl(r, g, b) {
  const mx = Math.max(r, g, b), mn = Math.min(r, g, b), l = (mx + mn) / 2, d = mx - mn;
  if (!d) return [0, 0, l];
  const hh = mx === r ? ((g - b) / d + 6) % 6 : mx === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [hh * 60, d / (1 - Math.abs(2 * l - 1)), l];
}
function toRgb([hh, s, l]) {
  const a = s * Math.min(l, 1 - l), f = (n) => { const k = (n + hh / 30) % 12; return l - a * clamp(Math.min(k - 3, 9 - k), -1, 1); };
  return [f(0), f(8), f(4)];
}
const luminance = (rgb) => rgb.map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((n, v, k) => n + v * [0.2126, 0.7152, 0.0722][k], 0);
function hueOfPixels(d) {
  const all = [];
  for (let k = 0; k < d.length; k += 4) all.push(toHsl(d[k] / 255, d[k + 1] / 255, d[k + 2] / 255));
  const mid = all.filter((c) => c[2] >= 0.08 && c[2] <= 0.92), kept = all.length - mid.length > 0.8 * all.length ? all : mid;
  if (!kept.length || kept.reduce((n, c) => n + c[1], 0) / kept.length < 0.06) return null;
  const bins = Array.from({ length: 12 }, () => ({ s: 0, x: 0, y: 0, n: 0 }));
  for (const [hh, s] of kept) {
    const b = bins[Math.min(11, Math.floor(hh / 30))], a = (hh * Math.PI) / 180;
    b.s += s; b.x += Math.cos(a) * s; b.y += Math.sin(a) * s; b.n += 1;
  }
  const top = bins.reduce((a, b) => (b.s > a.s ? b : a));
  const out = [((Math.atan2(top.y, top.x) * 180) / Math.PI + 360) % 360, Math.min(Math.min(top.s / top.n, 0.45) * 1.25, 0.62), 0.36];
  while (luminance(toRgb(out)) > 0.13 && out[2] > 0.1) out[2] -= 0.01;  // greens and yellows look brighter at the same lightness
  return toRgb(out).map((v) => Math.round(v * 255));
}
const HUES = new Map();  // cover address -> [r, g, b], or null for grey
// Calls back with the colour of `key`'s cover as soon as `img` has it.
function hueOf(img, key, done) {
  if (HUES.has(key)) return done(HUES.get(key));
  const read = () => {
    try {
      const c = h("canvas", { width: 16, height: 16 }), g = c.getContext("2d", { willReadFrequently: true });
      g.drawImage(img, 0, 0, 16, 16);
      HUES.set(key, hueOfPixels(g.getImageData(0, 0, 16, 16).data));
      done(HUES.get(key));
    } catch (e) { /* unreadable picture: the page keeps its grey */ }
  };
  if (img.complete && img.naturalWidth) read(); else img.addEventListener("load", read, { once: true });
}
const css = (rgb, k = 1) => (rgb ? `rgb(${rgb.map((v) => Math.min(255, Math.round(v * k))).join(" ")})` : "");

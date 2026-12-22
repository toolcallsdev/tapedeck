// Wrapped: your listening as a story, card by card, after Spotify Wrapped 2025: near-black and off-white papers, wide heavy
// type, op-art stripes and one loose line drawn across them, your minutes as one huge outlined number, then your top
// artist, your top five artists and songs, and a card with all of it to keep. Drawn on a canvas in the units of a
// 393 x 700 card, so it looks the same at any size. The Mac app draws the same cards (player/ui/src/view/wrapped.rs).
// Loaded by Profile (loadWrapped in people.js) the first time it is opened.
"use strict";

const WRAP = { W: 393, H: 700, SECS: 7, DARK: "#282729", LIGHT: "#f0efeb", VIOLET: "#9a8cff", GOLD: "#e0b400", RED: "#ff4b33", GREY: "#4a4a4a" };
const WIDE = '"Archivo Expanded", "Geist", sans-serif';
const TYPE = { kicker: [15, 20, "700 15px Geist"], body: [17, 23, "500 17px Geist"], small: [12.5, 17, "500 12.5px Geist"], list: [13.5, 18, "700 13.5px Geist"], row: [16, 21, `900 16px ${WIDE}`], title: [20, 26, `900 20px ${WIDE}`], name: [27, 34, `900 27px ${WIDE}`] };
const STORY = {
  minutes: { dark: true, pop: WRAP.VIOLET, title: "Minutes\nlistened" },
  artist: { dark: false, pop: WRAP.RED, title: "Your top\nartist" },
  artists: { dark: true, pop: WRAP.GOLD, title: "Top five\nartists" },
  songs: { dark: false, pop: WRAP.VIOLET, title: "Top five\nsongs" },
  summary: { dark: false, pop: WRAP.GOLD, title: "The whole\nstory" },
};
const inks = (c) => (STORY[c].dark ? { paper: WRAP.DARK, ink: WRAP.LIGHT } : { paper: WRAP.LIGHT, ink: WRAP.DARK });

// The cards this recap can fill, in order.
function storyCards(r) {
  if (!r.plays) return [];
  return ["minutes", ...(r.top_artists.length ? ["artist"] : []), ...(r.top_artists.length > 1 ? ["artists"] : []), ...(r.top_songs.length ? ["songs"] : []), "summary"];
}
// "That's 1 day and 14 hours." (minutes under an hour say nothing more).
function thatIs(minutes) {
  const unit = (n, one) => `${n} ${one}${n === 1 ? "" : "s"}`;
  const d = Math.floor(minutes / 1440), hr = Math.floor(minutes / 60) % 24, m = minutes % 60;
  if (!d && !hr) return "Every one of them counts.";
  if (!d) return m ? `That's ${unit(hr, "hour")} and ${unit(m, "minute")}.` : `That's ${unit(hr, "hour")} of music.`;
  return hr ? `That's ${unit(d, "day")} and ${unit(hr, "hour")}.` : `That's ${unit(d, "day")} straight.`;
}

const quart = (t) => 1 - (1 - clamp(t)) ** 4;
const rise = (t, from, d) => quart((t - from) / d);
const STEPS = 28;
// Point i of a smooth curve (Catmull-Rom) through pts.
function curve(pts, i) {
  const n = pts.length - 1, k = Math.min(Math.floor(i / STEPS), n - 1), u = (i - k * STEPS) / STEPS, g = (j) => pts[clamp(k + j, 0, n)];
  const [a, b, c, d] = [g(-1), g(0), g(1), g(2)];
  return [0, 1].map((x) => 0.5 * (2 * b[x] + (c[x] - a[x]) * u + (2 * a[x] - 5 * b[x] + 4 * c[x] - d[x]) * u * u + (3 * b[x] - a[x] - 3 * c[x] + d[x]) * u ** 3));
}
// The pen: everything in the card's own units.
function pen(g) {
  const alpha = (a, fn) => { if (a <= 0) return; const was = g.globalAlpha; g.globalAlpha = was * Math.min(1, a); fn(); g.globalAlpha = was; };
  const width = (s, font) => { g.font = font; return g.measureText(s).width; };
  const cut = (s, font, max) => { if (width(s, font) <= max) return s; let t = [...s]; while (t.length && g.measureText(`${t.join("").trimEnd()}…`).width > max) t.pop(); return `${t.join("").trimEnd()}…`; };
  const p = {
    width, cut,
    rect(x, y, w, hh, c, a = 1) { alpha(a, () => { g.fillStyle = c; g.fillRect(x, y, w, hh); }); },
    text(s, x, y, [size, line, font], c, centre = false, a = 1) {
      alpha(a, () => { g.font = font; g.fillStyle = c; g.textAlign = centre ? "center" : "left"; g.textBaseline = "alphabetic"; g.fillText(s, x, y + (line - size) / 2 + size * 0.79); });
    },
    // Text on a box of the other colour, as Wrapped labels names. Returns its width.
    label(s, x, y, type, ink, paper, max, a = 1) {
      const t = cut(s, type[2], max - 12), w = width(t, type[2]) + 12;
      p.rect(x, y, w, type[1] + 6, paper, a);
      p.text(t, x + 6, y + 3, type, ink, false, a);
      return w;
    },
    outlined(s, x, y, size, fill, edge) {
      g.font = `900 ${size}px ${WIDE}`;
      g.textAlign = "center"; g.textBaseline = "alphabetic"; g.lineJoin = "round";
      g.fillStyle = fill; g.fillText(s, x, y + size * 0.35);
      g.strokeStyle = edge; g.lineWidth = 1.6; g.strokeText(s, x, y + size * 0.35);
    },
    // A picture filling its box, or the first letter of the name where there is none.
    image(im, x, y, w, hh, a = 1, name = "") {
      alpha(a, () => {
        if (!im) {
          g.fillStyle = WRAP.GREY; g.fillRect(x, y, w, hh);
          g.fillStyle = WRAP.LIGHT; g.font = `900 ${w * 0.42}px ${WIDE}`; g.textAlign = "center"; g.textBaseline = "alphabetic";
          g.fillText(([...name.trim()][0] || "").toUpperCase(), x + w / 2, y + hh / 2 + w * 0.15);
          return;
        }
        const s = Math.max(w / im.width, hh / im.height), sw = w / s, sh = hh / s;
        g.drawImage(im, (im.width - sw) / 2, (im.height - sh) / 2, sw, sh, x, y, w, hh);
      });
    },
    // The loose line, drawn up to t of its length.
    line(pts, c, t = 1, thick = 2.2) {
      if (t <= 0) return;
      g.beginPath();
      g.moveTo(...pts[0]);
      for (let i = 1, end = Math.floor(Math.min(1, t) * (pts.length - 1) * STEPS); i <= end; i++) g.lineTo(...curve(pts, i));
      g.strokeStyle = c; g.lineWidth = thick; g.lineJoin = g.lineCap = "round"; g.stroke();
    },
    // Op-art stripes: rings round (cx, cy) seen through the window x, y, w, h. Ring `pop` takes the accent.
    rings(x, y, w, hh, cx, cy, step, ink, accent, pop, turn = 0) {
      const far = Math.max(...[[x, y], [x + w, y], [x, y + hh], [x + w, y + hh]].map(([a, b]) => Math.hypot(a - cx, b - cy)));
      g.save();
      g.beginPath(); g.rect(x, y, w, hh); g.clip();
      g.lineWidth = step;
      const off = ((turn % (2 * step)) + 2 * step) % (2 * step);
      for (let i = -1, n = Math.floor(far / (2 * step)) + 1; i <= n; i++) {
        const radius = (2 * i + 1) * step + off;
        if (radius <= 0) continue;
        g.beginPath(); g.arc(cx, cy, radius, 0, Math.PI * 2);
        g.strokeStyle = i === pop ? accent : ink; g.stroke();
      }
      g.restore();
    },
  };
  return p;
}

const LOOSE = [[-10, 190], [120, 140], [290, 116], [250, 170], [60, 100], [110, 20], [300, -30], [380, 60], [410, 150]];
const DRAW = {
  minutes(p, r, t, { ink }, pop) {
    p.line(LOOSE, ink, rise(t, 0.1, 1.6));
    p.rings(170, 540, WRAP.W - 170, WRAP.H - 540, WRAP.W + 10, WRAP.H + 30, 10, ink, pop, 9, t * 7);
    p.line([[-10, 610], [90, 632], [220, 596], [330, 520], [410, 478]], ink, rise(t, 0.5, 1.4));
    p.text(r.label, WRAP.W / 2, 56, TYPE.kicker, ink, true);
    // Counts up, then rests on the number.
    const full = r.minutes.toLocaleString("en-US"), size = Math.min((100 * (WRAP.W - 14)) / Math.max(1, p.width(full, `900 100px ${WIDE}`)), 118);
    p.outlined(Math.round(r.minutes * rise(t, 0.2, 1.5)).toLocaleString("en-US"), WRAP.W / 2, 330, size, pop, ink);
    const a = rise(t, 1.1, 0.6), dy = (1 - a) * 14;
    p.text(`You listened for ${full} ${r.minutes === 1 ? "minute" : "minutes"}.`, WRAP.W / 2, 406 + dy, TYPE.body, ink, true, a);
    p.text(thatIs(r.minutes), WRAP.W / 2, 430 + dy, TYPE.body, ink, true, a);
  },
  artist(p, r, t, { ink, paper }, pop) {
    const top = r.top_artists[0];
    p.rings(0, 96, WRAP.W, 150, WRAP.W * 0.15, 330, 11, ink, pop, 6, -t * 7);
    p.line([[-10, 600], [56, 520], [20, 400], [90, 590], [280, 640], [410, 556]], ink, rise(t, 0.3, 1.5));
    p.label("Your top artist", 26, 52, TYPE.title, paper, ink, WRAP.W - 52);
    const d = 292, x = (WRAP.W - d) / 2, y = 150 + (1 - rise(t, 0.15, 0.7)) * 40;
    p.rect(x - 4, y - 4, d + 8, d + 8, ink);
    p.image(top.picture, x, y, d, d, 1, top.name);
    const a = rise(t, 0.6, 0.6), type = p.width(top.name, TYPE.name[2]) <= WRAP.W - 60 ? TYPE.name : TYPE.title, name = p.cut(top.name, type[2], WRAP.W - 60);
    p.label(name, (WRAP.W - p.width(name, type[2]) - 12) / 2, 474 + (1 - a) * 14, type, paper, ink, WRAP.W - 40, a);
    p.text(`${top.plays.toLocaleString("en-US")} of their songs played`, WRAP.W / 2, 536 + (1 - a) * 14, TYPE.body, ink, true, a);
  },
  // The five artists (or songs): numbers, a strip of pictures in one frame, names in boxes.
  five(p, rows, t, { ink, paper }, title) {
    p.label(title, (WRAP.W - p.width(title, TYPE.title[2]) - 12) / 2, 100, TYPE.title, paper, ink, WRAP.W - 40);
    const d = 90, gap = 2, x = 60, y = 148, n = Math.min(rows.length, 5);
    p.rect(x - gap, y - gap, d + 2 * gap, (n * d + (n + 1) * gap) * rise(t, 0.1, 0.8), ink);
    rows.slice(0, 5).forEach(({ name, sub, picture }, i) => {
      const e = rise(t, 0.25 + i * 0.12, 0.6);
      if (e <= 0) return;
      const top = y + i * (d + gap), mid = top + d / 2, lx = x + d + 16 + (1 - e) * 36, max = WRAP.W - (x + d + 16) - 14;
      p.image(picture, x, top, d, d, e, name);
      p.text(String(i + 1), 32, mid - TYPE.name[1] / 2, TYPE.name, ink, true, e);
      p.label(name, lx, mid - (sub ? 26 : 15), TYPE.row, paper, ink, max, e);
      if (!sub) return;
      const s = p.cut(sub, TYPE.small[2], max - 12);
      p.rect(lx, mid + 6, p.width(s, TYPE.small[2]) + 12, TYPE.small[1] + 4, paper, e);
      p.text(s, lx + 6, mid + 8, TYPE.small, ink, false, e);
    });
  },
  artists(p, r, t, c, pop) {
    p.rings(0, 66, 174, 118, -40, 260, 11, c.ink, pop, 7, t * 6);
    p.rings(296, 420, WRAP.W - 296, WRAP.H - 420, WRAP.W + 90, WRAP.H + 40, 10, c.ink, pop, 7, -t * 6);
    p.line([[410, 80], [300, 110], [200, 150], [290, 20], [360, -10]], c.ink, rise(t, 0.3, 1.3));
    DRAW.five(p, r.top_artists.map((a) => ({ name: a.name, sub: "", picture: a.picture })), t, c, "Your top artists");
  },
  songs(p, r, t, c, pop) {
    p.rings(230, 40, WRAP.W - 230, 120, WRAP.W, 220, 10, c.ink, pop, 8, t * 6);
    p.rings(0, 622, 120, WRAP.H - 622, -10, WRAP.H + 20, 10, c.ink, pop, 5, -t * 6);
    p.line([[-10, 90], [90, 40], [180, 100], [110, 150], [60, 60], [200, -10]], c.ink, rise(t, 0.3, 1.3));
    DRAW.five(p, r.top_songs.map((s) => ({ name: s.title || "", sub: s.artist || "", picture: s.picture })), t, c, "Your top songs");
  },
  // Everything on one card, to keep: the picture, both lists and the minutes.
  summary(p, r, t, { ink, paper }, pop, g) {
    const x = 34, y = 54 + (1 - rise(t, 0, 0.7)) * 30, w = WRAP.W - 68, tall = 560;
    p.rect(x - 1.5, y - 1.5, w + 3, tall + 3, ink);
    p.rect(x, y, w, tall, paper);
    p.rect(x, y, 66, 262, pop);
    p.rings(x + 66, y, w - 66, 262, x + w, y + 262, 11, ink, ink, 99, t * 5);
    // The year stands on its side in the gold strip.
    const year = /^\d{4}$/.test(r.label.replace(/\D/g, "")) ? r.label.replace(/\D/g, "") : r.label, size = Math.min((60 * 250) / Math.max(1, p.width(year, `900 60px ${WIDE}`)), 66);
    g.save(); g.translate(x + 33, y + 131); g.rotate(-Math.PI / 2); p.outlined(year, 0, 0, size, paper, ink); g.restore();
    const d = 222, px = x + w - d - 14, py = y + 14;
    p.rect(px - 2, py - 2, d + 4, d + 4, ink);
    p.image((r.top_artists[0] || {}).picture || (r.top_songs[0] || {}).picture, px, py, d, d);
    const half = w / 2 - 24, list = (title, names, lx) => {
      p.text(title, lx, y + 282, TYPE.small, ink);
      names.slice(0, 5).forEach((n, i) => p.text(p.cut(`${i + 1} ${n}`, TYPE.list[2], half), lx, y + 304 + i * TYPE.list[1], TYPE.list, ink));
    };
    list("Top artists", r.top_artists.map((a) => a.name), x + 18);
    list("Top songs", r.top_songs.map((s) => s.title || ""), x + w / 2 + 6);
    p.text("Minutes listened", x + 18, y + 432, TYPE.small, ink);
    p.text(r.minutes.toLocaleString("en-US"), x + 18, y + 450, TYPE.name, ink);
    p.text("Period", x + w / 2 + 6, y + 432, TYPE.small, ink);
    const small = Math.min(16, (16 * half) / Math.max(1, p.width(r.label, TYPE.row[2])));  // "September 2026" fits its half
    p.text(r.label, x + w / 2 + 6, y + 454, [small, 21, `900 ${small}px ${WIDE}`], ink);
    p.text("tapedeck", x + 18, y + tall - 38, TYPE.row, ink);
  },
};
function drawStory(canvas, card, r, t) {
  const g = canvas.getContext("2d"), s = canvas.width / WRAP.W, c = inks(card);
  g.setTransform(s, 0, 0, s, 0, 0);
  g.fillStyle = c.paper;
  g.fillRect(0, 0, WRAP.W, WRAP.H);
  DRAW[card](pen(g), r, t, c, STORY[card].pop, g);
}

// Profile's row: each card's cover, its paper, stripes and line, in shares of the square's side.
const COVERS = {
  minutes: [[0.5, 0.8, 0.5, 0.2, 0.98, 1.05, 0.026, 6], [[-0.03, 0.22], [0.3, 0.08], [0.62, 0.02], [0.45, 0.14], [0.1, 0.16], [0.5, -0.03]]],
  artist: [[0, 0.82, 1, 0.18, 0.2, 1.25, 0.032, 5], [[-0.03, 0.1], [0.22, 0.26], [0.55, 0.2], [0.8, 0.05], [0.66, 0.02], [0.72, 0.22], [1.03, 0.18]]],
  artists: [[0.62, 0, 0.38, 0.24, 1.02, -0.02, 0.026, 4], [[-0.03, 0.8], [0.2, 0.92], [0.46, 0.84], [0.34, 0.76], [0.28, 0.9], [0.6, 0.97], [1.03, 0.82]]],
  songs: [[0, 0.78, 0.44, 0.22, 0, 1.02, 0.026, 5], [[0.4, -0.03], [0.58, 0.16], [0.86, 0.2], [0.92, 0.06], [0.74, 0.08], [0.84, 0.28], [1.03, 0.3]]],
  summary: [[0.6, 0.76, 0.4, 0.24, 0.8, 1, 0.028, 2], [[-0.03, 0.3], [0.16, 0.12], [0.4, 0.18], [0.3, 0.28], [0.18, 0.18], [0.5, 0.04], [1.03, 0.14]]],
};
function storyCover(card, open) {
  const side = 232 * Math.min(2, Math.ceil(devicePixelRatio || 1)), c = inks(card), canvas = h("canvas", { width: side, height: side, "aria-hidden": "true" }), g = canvas.getContext("2d");
  const [[x, y, w, hh, cx, cy, step, pop], line] = COVERS[card], p = pen(g);
  g.scale(side, side);
  p.rect(0, 0, 1, 1, c.paper);
  p.rings(x, y, w, hh, cx, cy, step, c.ink, STORY[card].pop, pop);
  p.line(line, c.ink, 1, 0.0072);
  return h("button", { type: "button", class: `story-card${STORY[card].dark ? " dark" : ""}`, onclick: open }, canvas, h("b", { text: STORY[card].title }));
}
const storyRow = (r) => carousel(storyCards(r).map((c, i) => storyCover(c, () => openStory(r, i))), "stories");

const pictures = new Map();
function picture(url, size) {
  if (!url) return Promise.resolve(null);
  const src = cover({ cover: url }, size);
  if (!pictures.has(src)) pictures.set(src, new Promise((done) => { const im = new Image(); im.onload = () => done(im); im.onerror = () => done(null); im.src = src; }));
  return pictures.get(src);
}
// The recap with its pictures beside the names; each lands as it loads.
function withPictures(r) {
  const of = (list) => list.slice(0, 5).map((x) => ({ ...x })), out = { ...r, top_artists: of(r.top_artists), top_songs: of(r.top_songs) };
  out.ready = Promise.all([...out.top_artists, ...out.top_songs].map((x, i) => picture(x.cover, i ? 320 : 640).then((im) => { x.picture = im; })));
  return out;
}

// The story over the whole window: the card, the bars that say how far along it is, arrows, Save picture and, when this
// account is connected to the Backrooms, Add to Backrooms story. Pressing the left third
// goes back, the rest goes on; holding it stops the clock; arrow keys and Escape work too.
let story = null;
function openStory(recap, i = 0) {
  closeStory();
  const r = withPictures(recap), list = storyCards(r), canvas = h("canvas", { role: "img" });
  const strips = list.map(() => h("i"));
  const step = (d) => { const to = st.i + d; if (to < 0) return show(0); if (to >= list.length) return closeStory(); show(to); };
  const go = (dir, name, words) => h("button", { type: "button", class: `ico filled story-go ${dir < 0 ? "l" : "r"}`, "aria-label": words, onclick: () => step(dir) }, icon(name));
  const save = h("button", { type: "button", class: "story-save", onclick: () => saveStory(r, list[st.i], save) }, SAVE);
  const send = SOCIAL.link && SOCIAL.link.connected ? h("button", { type: "button", class: "story-save", onclick: () => sendStory(r, list[st.i], send) }, "Add to Backrooms story") : null;
  const [prev, next] = [go(-1, "caret-left", "Previous card"), go(1, "caret-right", "Next card")];
  const card = h("div", { class: "story", onpointerdown: (e) => { if (!e.target.closest("button")) { st.held = true; st.downAt = performance.now(); } },
    onpointerup: (e) => { const quick = performance.now() - st.downAt < 350; if (!st.held) return; st.held = false; if (quick) step(e.clientX - card.getBoundingClientRect().left < card.offsetWidth / 3 ? -1 : 1); }, onpointercancel: () => { st.held = false; } },
  canvas, h("div", { class: "story-bars", "aria-hidden": "true" }, strips.map((s) => h("span", {}, s))), h("div", { class: "story-acts" }, save, send));
  const el = h("div", { id: "story", class: "story-over", role: "dialog", "aria-modal": "true", "aria-label": "Your Wrapped", onclick: (e) => { if (e.target === el || e.target === body) closeStory(); } });
  const close = h("button", { type: "button", class: "ico filled story-x", "aria-label": "Close", onclick: () => closeStory() }, icon("x"));
  const body = h("div", { class: "story-row" }, prev, card, next);
  el.append(body, close);
  const st = (story = { el, i, t: 0, held: false, downAt: 0, back: document.activeElement });
  const size = () => { const dpr = Math.min(2, devicePixelRatio || 1), w = card.clientWidth; canvas.width = Math.round(w * dpr); canvas.height = Math.round((w * dpr * WRAP.H) / WRAP.W); drawStory(canvas, list[st.i], r, calm.matches ? 60 : st.t); };
  function show(k) {
    st.i = k; st.t = 0;
    save.textContent = SAVE;
    card.dataset.card = list[k];
    card.classList.toggle("dark", STORY[list[k]].dark);
    canvas.setAttribute("aria-label", storyWords(r, list[k]));
    strips.forEach((s, j) => { s.style.transform = `scaleX(${j < k ? 1 : 0})`; });
    prev.style.visibility = k ? "" : "hidden";
    next.style.visibility = k + 1 < list.length ? "" : "hidden";
    drawStory(canvas, list[k], r, calm.matches ? 60 : 0);
  }
  const run = (dt) => {
    if (story !== st) return false;
    if (st.held || document.hidden) return true;
    st.t += dt;
    drawStory(canvas, list[st.i], r, st.t);
    strips[st.i].style.transform = `scaleX(${clamp(st.t / WRAP.SECS)})`;
    if (st.t >= WRAP.SECS && st.i + 1 < list.length) show(st.i + 1);
    return true;
  };
  st.key = (e) => {
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") { e.preventDefault(); step(e.key === "ArrowRight" ? 1 : -1); }
  };
  document.addEventListener("keydown", st.key);
  document.body.append(el);
  hold(el);
  st.watch = new ResizeObserver(size);
  st.watch.observe(card);
  if (!calm.matches) el.animate([{ opacity: 0 }, { opacity: 1 }], 160);
  show(i);
  focusIn(el, close);
  // With less motion asked for, the story waits to be turned by hand.
  if (!calm.matches) move(run);
  const again = () => { if (story === st) drawStory(canvas, list[st.i], r, calm.matches ? 60 : st.t); };
  r.ready.then(again);
  document.fonts.load(`900 40px ${WIDE}`, "0").then(again);
}
function closeStory() {
  if (!story) return false;
  const { el, key, back, watch } = story;
  story = null;
  document.removeEventListener("keydown", key);
  watch.disconnect();
  el.remove();
  release(el);
  if (back && back.isConnected) back.focus();
  return true;
}
// What a card says, for a screen reader.
function storyWords(r, card) {
  const names = (l) => l.map((x, i) => `${i + 1}. ${x.name || x.title}`).join(", ");
  return { minutes: `${r.label}. You listened for ${r.minutes.toLocaleString("en-US")} minutes. ${thatIs(r.minutes)}`, artist: r.top_artists[0] ? `Your top artist: ${r.top_artists[0].name}, ${r.top_artists[0].plays} songs played` : "", artists: `Your top artists: ${names(r.top_artists)}`, songs: `Your top songs: ${names(r.top_songs)}`,
    summary: `${r.label}. Top artists: ${names(r.top_artists)}. Top songs: ${names(r.top_songs)}. ${r.minutes.toLocaleString("en-US")} minutes listened.` }[card];
}
// The card as a picture, 1080 wide. Covers come through /api/cover, same origin, so the canvas can be saved.
const SAVE = "Save picture";
async function storyPicture(r, card) {
  await Promise.all([r.ready, document.fonts.load(`900 40px ${WIDE}`, "0")]);
  const canvas = h("canvas", { width: 1080, height: Math.round((1080 * WRAP.H) / WRAP.W) });
  drawStory(canvas, card, r, 60);
  const blob = await new Promise((ok) => canvas.toBlob(ok, "image/png"));
  if (!blob) throw new Error("Couldn't make the picture");
  return blob;
}
const storyFile = (r, card) => `tapedeck-wrapped-${r.period}-${card}.png`;
function intoDownloads(blob, name) {
  const a = h("a", { href: URL.createObjectURL(blob), download: name });
  document.body.append(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 10000);
}
// A phone offers its share sheet (that is where its photos are); elsewhere the file is downloaded.
async function saveStory(r, card, button) {
  button.disabled = true;
  try {
    const blob = await storyPicture(r, card), name = storyFile(r, card), file = new File([blob], name, { type: "image/png" });
    if (PHONE() && navigator.canShare && navigator.canShare({ files: [file] })) {
      try { await navigator.share({ files: [file], title: `My ${r.label} in Tapedeck` }); return; } catch (err) { if (err.name === "AbortError") return; }
    }
    intoDownloads(blob, name);
    button.textContent = "Saved to your downloads";
  } catch (err) { toast(plainError(err), true); } finally { button.disabled = false; }
}
// Copies the card and opens the Backrooms' story page, where it is pasted. The picture is handed over as a promise: Safari
// takes a clipboard write only inside the press itself. The new tab opens after the copy, because a page that has lost
// focus may not write to the clipboard.
const STORY_PAGE = `${BACKROOMS}/?story=card`;
async function sendStory(r, card, button) {
  button.disabled = true;
  const blob = storyPicture(r, card), open = () => { const w = window.open(STORY_PAGE, "_blank"); if (w) w.opener = null; return !!w; };
  try {
    let words = "Copied. Press Paste in the Backrooms.";
    try {
      if (!navigator.clipboard || !navigator.clipboard.write || !window.ClipboardItem) throw new Error("no clipboard");  // plain http, or an old browser
      await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
    } catch {
      intoDownloads(await blob, storyFile(r, card));
      words = "This browser can't copy pictures here, so it is in your downloads. Add it in the Backrooms.";
    }
    const opened = open();
    toast(words, false, opened ? null : { label: "Open the Backrooms", fn: open }, 12000);
  } catch (err) { toast(plainError(err), true); } finally { button.disabled = false; }
}

// The player's side of a jam: keep this speaker in the same second as everyone's, and pass the buttons on.
// The server owns the queue, the turn and the clock (docs/api.md, "Jams"); nothing here decides what plays.
"use strict";

/**
 * hooks: load(tracks, index, playing) cues a song; queue(tracks, index) redraws; changed(state) for the screen;
 * again() loads the playing song anew after its stream failed;
 * has(track): this very song is already loaded, so starting a jam from it must not touch the sound;
 * blocked() when the browser wants a tap first; over(reason) once, when the jam ends for us.
 */
function createJam({ audio, api, load, again, queue, changed, blocked, over, has = () => false }) {
  const SEEK = 2.5, NUDGE = 0.25, CLOSE = 0.08;  // seconds off: jump, speed up or slow down, near enough
  const WAITS = [1000, 2000, 4000, 8000, 15000];
  let s = null;  // the last State
  let samples = [];  // our clock minus the server's, newest last; the smallest had the least delay
  let held = false;  // paused on this speaker only: by hand, by headphones, or by the browser
  let landing = false;  // a song just loaded or resumed: go to the right second, however small the difference
  let pausing = false;  // Pause was pressed, and its two seconds are not over
  let ask = null, timer = null, clock = null;

  const target = () => (s.position_ms + (s.paused ? 0 : Date.now() - Math.min(...samples) - s.server_now_ms)) / 1000;
  const playing = () => s.queue[s.index] || null;
  const tracks = () => s.queue.map((q) => q.track);

  function seek(to) {
    audio.currentTime = Math.max(0, Number.isFinite(audio.duration) ? Math.min(to, audio.duration) : to);
    audio.playbackRate = 1;
    landing = false;
  }
  function start() {
    if (audio.ended && target() > audio.duration - SEEK) return;  // over here, and the next song is on its way: play() would begin it again
    if (audio.error) again();  // play() alone never gets a failed song going
    landing = true;
    align();
    const was = s;
    const p = audio.play();
    if (p) p.catch((err) => { if (s && was && err.name === "NotAllowedError") { held = true; blocked(); } });
  }
  function align() {
    if (!s || held || !playing() || audio.error || !audio.readyState || audio.seeking) return;
    const to = target(), off = audio.currentTime - to;
    if (s.paused) { if (Math.abs(off) > NUDGE) seek(to); return; }
    if (Number.isFinite(audio.duration) && to > audio.duration - 0.3) return;  // the server is about to move on
    if (Math.abs(off) > (landing ? NUDGE : SEEK)) seek(to);
    else if (Math.abs(off) > NUDGE) audio.playbackRate = off > 0 ? 0.96 : 1.04;
    else if (Math.abs(off) <= CLOSE || (audio.playbackRate > 1) === (off > 0)) audio.playbackRate = 1;
    landing = false;
  }

  function apply(next) {
    if (s && next.rev < s.rev) return;
    if (next.state === "ended") return stop(next.reason);
    const before = s && playing(), resumed = s && s.paused;
    s = next;
    samples = [...samples, Date.now() - next.server_now_ms].slice(-8);
    const now = playing();
    if (now && (before ? before.id !== now.id : !has(now.track))) {
      load(tracks(), s.index, !s.paused && !held);
      landing = true;
      if (!s.paused && !held) start();
    } else {
      queue(tracks(), s.index);
      if (!now) audio.pause();
      else if (s.paused) { if (!audio.paused) audio.pause(); align(); }
      else if (audio.paused && !held && (resumed || !audio.error)) start();  // a failed song waits for Play: this runs every 25 s
      else align();
    }
    changed(s);
  }

  async function listen(tries = 0) {
    const mine = (ask = new AbortController()), id = s.id;
    try {
      const next = await api(`/api/jams/${id}?rev=${s.rev}&wait=25`, { signal: mine.signal });
      if (ask !== mine) return;
      apply(next);
      if (s) listen();
    } catch (err) {
      if (ask !== mine) return;
      if (err.status === 404 || err.status === 403) return stop("lost");  // 403: they may not use jams any more
      timer = setTimeout(() => { if (ask === mine) listen(tries + 1); }, WAITS[Math.min(tries, WAITS.length - 1)]);
    }
  }

  function stop(reason) {
    if (!s) return;
    if (ask) ask.abort();
    clearTimeout(timer);
    clearInterval(clock);
    s = ask = null;
    samples = [];
    held = landing = false;
    audio.playbackRate = 1;
    if (reason) over(reason);
  }

  function act(type, body = {}) {
    if (!s) return Promise.resolve();
    const id = s.id;
    return api(`/api/jams/${id}/act`, { method: "POST", body: { type, ...body } }).then((next) => { if (s && s.id === id) apply(next); });
  }
  const now = () => (playing() ? { item: playing().id } : {});
  const itemAt = (k) => (s.queue[k] ? s.queue[k].id : -1);

  return {
    get on() { return !!s; },
    get state() { return s; },
    get held() { return held; },
    enter(state) { stop(); clock = setInterval(align, 1000); apply(state); if (s) listen(); },
    stop,
    align,
    act,
    leave() { const id = s && s.id; stop(); return id ? api(`/api/jams/${id}/leave`, { method: "POST" }) : Promise.resolve(); },
    toggle() {
      if (held || (audio.error && audio.paused)) { held = false; if (s.paused) return s.can_control ? act("resume") : changed(s); start(); return changed(s); }
      const here = () => { if (s && !s.paused) { held = true; audio.pause(); changed(s); } };
      if (!s.can_control) return here();
      if (s.paused) return act("resume");
      // A no, or no answer: this speaker stops at least. A server that sleeps doesn't even refuse, so it has two seconds.
      if (pausing) return;  // pressed again meanwhile: a second timer would stop a Play that comes after the first
      let late = false;
      pausing = true;
      const wait = setTimeout(() => { late = true; pausing = false; here(); }, 2000);
      return act("pause").then(() => { if (late) held = false; }, (err) => { if (!late) here(); throw err; })  // answered after all: paused with everyone
        .finally(() => { clearTimeout(wait); if (!late) pausing = false; });
    },
    hold() { if (s) held = true; },
    pausedOutside() { if (s && !s.paused && !audio.ended && playing()) { held = true; changed(s); } },
    next: () => act("next", now()),
    previous: () => act("previous", now()),
    seek: (seconds) => act("seek", { position_ms: Math.round(seconds * 1000) }),
    ended: () => act("ended", now()),
    playAt: (k) => act("play", { item: itemAt(k) }),
    move: (from, to) => act("move", { item: itemAt(from), to }),
    remove: (k) => act("remove", { item: itemAt(k) }),
  };
}

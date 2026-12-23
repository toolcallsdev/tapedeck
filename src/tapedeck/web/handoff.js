// One playback handoff owns its lookup, seek, gesture prompt and stream until replaced or cancelled.
"use strict";

/**
 * @typedef {{video_id: string, title: string, artists?: string[], cover?: string}} Song
 * @typedef {{track: Song, seconds: number, play: () => void}} PlayPrompt
 * @typedef {{controller: AbortController, sequence: number, offset: number, stamp: number,
 *   paused: boolean, positionMs: number, host: string|null, id?: string, track?: Song|null,
 *   blocked?: boolean, expiry?: number}} Handoff
 * @typedef {{appSlug: string, kind: string, itemId: string, positionMs: number,
 *   paused: boolean, serverNowMs: number, expiresAt: string}} Snapshot
 * @param {{audio: HTMLAudioElement, api: (url: string, options: RequestInit) => Promise<Song>,
 *   cue: (song: Song) => void, status: (host: string|null, prompt: PlayPrompt|null) => void,
 *   notify: (message: string) => void}} player
 */
function createHandoff({ audio, api, cue, status, notify }) {
  const videoId = /^[A-Za-z0-9_-]{11}$/;
  /** @type {Handoff|null} */
  let active = null;

  function detach() {
    if (!active) return;
    active.controller.abort();
    clearTimeout(active.expiry);
    active = null;
    status(null, null);
  }

  /** @param {Handoff} s @param {string} message */
  function fail(s, message) {
    if (active !== s) return;
    if (s.host && s.track) audio.pause();
    detach();
    notify(message);
  }

  /** @param {Handoff} s */
  function target(s) {
    const elapsed = s.host && !s.paused ? performance.now() - s.stamp : 0;
    const seconds = (s.positionMs + elapsed) / 1000;
    return Number.isFinite(audio.duration) ? Math.min(seconds, audio.duration) : seconds;
  }

  /** @param {Handoff} s */
  function play(s) {
    const track = s.track;
    if (!track) return;
    s.blocked = false;
    status(s.host, null);
    audio.play().catch(err => {
      if (s !== active || track !== s.track || s.paused || err.name === "AbortError") return;
      if (err.name !== "NotAllowedError") return fail(s, "This song couldn't play.");
      s.blocked = true;
      status(s.host, { track, seconds: target(s), play: () => {
        if (s !== active || track !== s.track || s.paused) return;
        if (audio.readyState) audio.currentTime = target(s);
        play(s);
      } });
    });
  }

  /** @param {Handoff} s @param {string} id */
  async function load(s, id) {
    s.id = id;
    const request = ++s.sequence;
    try {
      const track = await api(`/api/track/${id}`, { signal: s.controller.signal });
      if (s !== active || request !== s.sequence) return;
      if (track.video_id !== id) throw new Error();
      s.track = track;
      cue(track);
      audio.addEventListener("loadedmetadata", () => {
        if (s === active && track === s.track) audio.currentTime = target(s);
      }, { once: true, signal: s.controller.signal });
      if (!s.paused) play(s);
    } catch {
      if (request === s.sequence) fail(s, "This song is unavailable.");
    }
  }

  /** @param {Handoff} s @param {Snapshot} a */
  function sync(s, a) {
    const ttl = Date.parse(a.expiresAt) - a.serverNowMs;
    if (a.appSlug !== "tapedeck" || a.kind !== "listening" || !videoId.test(a.itemId) ||
        typeof a.paused !== "boolean" || !Number.isFinite(a.positionMs) || a.positionMs < 0 ||
        !Number.isFinite(a.serverNowMs) || !Number.isFinite(ttl) || ttl <= 0) {
      return fail(s, "Listening session ended.");
    }
    // positionMs already includes playback up to serverNowMs. Align that clock to the
    // least delayed frame so far. A slow local metadata lookup still counts as playback.
    s.offset = Math.min(s.offset, performance.now() - a.serverNowMs);
    s.stamp = a.serverNowMs + s.offset;
    s.positionMs = a.positionMs;
    s.paused = a.paused;
    clearTimeout(s.expiry);
    s.expiry = setTimeout(() => fail(s, "Listening session ended."), ttl);
    if (a.itemId !== s.id) {
      if (s.track) audio.pause();
      s.track = null;
      s.blocked = false;
      status(s.host, null);
      load(s, a.itemId);
      return;
    }
    if (!s.track) return; // the pending lookup will use the latest frame
    const seconds = target(s);
    if (audio.readyState && Math.abs(audio.currentTime - seconds) > 2.5) audio.currentTime = seconds;
    if (s.paused) {
      if (!audio.paused) audio.pause();
      if (s.blocked) status(s.host, null);
      s.blocked = false;
    } else if (audio.ended && seconds > audio.duration - 2.5) {
      // Over here, and the host's next song is on its way: play() would begin this one again.
    } else if (audio.paused && !s.blocked) play(s);
  }

  /** @param {Handoff} s @param {string} origin @param {string} token */
  async function follow(s, origin, token) {
    try {
      // EventSource cannot send an Authorization header. Keep the bearer off URLs and
      // separate from TapeDeck's own API credentials, even on redirects.
      const response = await fetch(`${origin}/api/integrations/follow/${s.host}`, {
        headers: { Authorization: `Bearer ${token}`, Accept: "text/event-stream" },
        cache: "no-store", credentials: "omit", redirect: "error", signal: s.controller.signal,
      });
      if (!response.ok || !response.body || !response.headers.get("content-type")?.startsWith("text/event-stream")) throw new Error();
      const reader = response.body.getReader(), decoder = new TextDecoder();
      let pending = "";
      while (active === s) {
        const { done, value } = await reader.read();
        if (done || active !== s) break;
        pending += decoder.decode(value, { stream: true });
        const frames = pending.split(/\r?\n\r?\n/);
        pending = frames.pop() || "";
        if (pending.length > 65536) throw new Error();
        for (const frame of frames) {
          const lines = frame.split(/\r?\n/);
          const event = lines.find(line => line.startsWith("event:"))?.slice(6).trim();
          if (event === "ended") return fail(s, "Listening session ended.");
          if (event === "activity") {
            const data = lines.filter(line => line.startsWith("data:")).map(line => line.slice(5)).join("\n");
            sync(s, JSON.parse(data));
            if (active !== s) return;
          }
        }
      }
    } catch { /* never surface a URL, credential or network error body */ }
    fail(s, "Couldn’t stay connected. Open Listen Along again.");
  }

  /** @param {string} hash */
  function open(hash) {
    detach();
    const [path, query] = hash.split("?");
    const params = new URLSearchParams(query);
    /** @type {Handoff} */
    const s = { controller: new AbortController(), sequence: 0, offset: Infinity, stamp: 0,
      paused: false, positionMs: 0, host: null };
    if (path.startsWith("#/listen-along/")) {
      const host = path.slice("#/listen-along/".length);
      const token = params.get("token"), origin = params.get("origin") || "";
      const dev = /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])(:\d{1,5})?$/.test(origin);
      if (!/^[a-z0-9_]{3,20}$/.test(host) || !token ||
          (origin !== "https://thebackrooms.app" && !dev)) return notify("Invalid Listen Along link.");
      s.host = host;
      active = s;
      status(host, null);
      follow(s, origin, token);
      return;
    }
    const id = path.slice("#/play/".length);
    if (!path.startsWith("#/play/") || !videoId.test(id)) return notify("Invalid song link.");
    const t = params.get("t") || "";
    s.positionMs = /^\d+(\.\d+)?$/.test(t) && Number.isFinite(Number(t) * 1000) ? Number(t) * 1000 : 0;
    active = s;
    load(s, id);
  }

  return { open, detach, get on() { return !!active; }, get following() { return !!active?.host; } };
}

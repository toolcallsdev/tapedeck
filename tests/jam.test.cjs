// The jam player (src/tapedeck/web/jam.js) with a controllable clock, audio element and server.
const test = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const code = readFileSync(path.join(__dirname, "../src/tapedeck/web/jam.js"), "utf8");
const item = (id, title, added_by = null) => ({ id, track: { video_id: title.padEnd(11, "x"), title }, added_by });

function rig(over = {}) {
  const w = { now: 1_000_000, acts: [], loads: [], said: [], timers: [], answers: [] };
  // At its end an element is paused, and play() then starts it from the beginning (the HTML standard).
  const audio = { paused: true, currentTime: 0, duration: 200, readyState: 4, seeking: false, get ended() { return this.currentTime >= this.duration; }, playbackRate: 1,
    play() { if (w.refuse) return Promise.reject(Object.assign(new Error("no"), { name: "NotAllowedError" })); if (this.ended) this.currentTime = 0; this.paused = false; return Promise.resolve(); },
    pause() { this.paused = true; } };
  const state = (more = {}) => ({ id: "jam-1", rev: 1, state: "live", reason: null, name: "Sara's Jam", me: "p2", role: "guest", can_control: true,
    guest_control: true, people: [], queue: [item(1, "A"), item(2, "B"), item(3, "C")], index: 0, paused: false, position_ms: 10000,
    server_now_ms: w.now + 500, host_away: false, invite: { code: "X" }, ...more });
  const api = (url, opts = {}) => {
    if (opts.method === "POST") { w.acts.push([url, opts.body]); return Promise.resolve(state({ rev: 2 })); }
    return new Promise((resolve, reject) => { w.answers.push({ url, resolve, reject }); });
  };
  const sandbox = { Date: { now: () => w.now }, setTimeout: (fn, ms) => (w.timers.push({ fn, ms }), w.timers.length), clearTimeout: (id) => { if (id) w.timers[id - 1].fn = () => {}; },
    setInterval: (fn) => { w.second = fn; return 1; }, clearInterval: () => { w.second = null; }, AbortController, encodeURIComponent, console };
  vm.runInNewContext(`${code}\nthis.createJam = createJam;`, sandbox);
  const jam = sandbox.createJam({ audio, api,
    load(queue, index, play) { w.loads.push([queue[index].title, play]); audio.currentTime = 0; audio.paused = !play; w.queue = queue; },
    queue(queue, index) { w.queue = queue; w.index = index; },
    changed: (s) => { w.shown = s; }, blocked: () => { w.blocked = true; }, over: (why) => { w.over = why; }, ...over });
  const tick = (ms = 1000) => { w.now += ms; if (!audio.paused) audio.currentTime += (ms / 1000) * audio.playbackRate; if (w.second) w.second(); };
  return { w, audio, jam, state, tick };
}
const settle = () => new Promise((r) => setImmediate(r));
const near = (got, want, by = 0.05) => assert.ok(Math.abs(got - want) <= by, `${got} is not near ${want}`);

test("joining loads the song and lands on everyone's second", async () => {
  const { w, audio, jam, state, tick } = rig();
  jam.enter(state());
  assert.deepEqual(w.loads, [["A", true]]);
  near(audio.currentTime, 10);
  tick();
  near(audio.currentTime, 11);
  assert.equal(audio.playbackRate, 1);
  assert.match(w.answers[0].url, /\/api\/jams\/jam-1\?rev=1&wait=25$/);
});

test("a small drift is closed by speed, a big one by a seek", () => {
  const { audio, jam, state, tick } = rig();
  jam.enter(state());
  audio.currentTime += 1;
  tick();
  assert.equal(audio.playbackRate, 0.96);
  audio.currentTime -= 2.5;
  tick();
  assert.equal(audio.playbackRate, 1.04);
  let seconds = 2;
  for (; seconds < 62 && audio.playbackRate !== 1; seconds++) tick();
  assert.equal(audio.playbackRate, 1);
  near(audio.currentTime, 10 + seconds, 0.1);
  audio.currentTime += 9;
  tick();
  near(audio.currentTime, 11 + seconds);
  assert.equal(audio.playbackRate, 1);
});

test("news moves everyone: next song, pause, resume", async () => {
  const { w, audio, jam, state } = rig();
  jam.enter(state());
  w.answers[0].resolve(state({ rev: 5, index: 1, position_ms: 0, queue: [item(1, "A"), item(2, "B")] }));
  await settle();
  assert.deepEqual(w.loads.at(-1), ["B", true]);
  assert.match(w.answers[1].url, /rev=5/);
  w.answers[1].resolve(state({ rev: 6, index: 1, paused: true, position_ms: 4000, queue: [item(1, "A"), item(2, "B")] }));
  await settle();
  assert.equal(audio.paused, true);
  near(audio.currentTime, 4);
  assert.equal(w.loads.length, 2, "the same song is not loaded again");
  w.answers[2].resolve(state({ rev: 7, index: 1, position_ms: 4000, queue: [item(1, "A"), item(2, "B")] }));
  await settle();
  assert.equal(audio.paused, false);
});

test("a change in the queue alone does not touch the music", async () => {
  const { w, audio, jam, state } = rig();
  jam.enter(state());
  audio.currentTime = 10.1;
  w.answers[0].resolve(state({ rev: 2, queue: [item(1, "A"), item(9, "New"), item(2, "B")] }));
  await settle();
  assert.equal(w.loads.length, 1);
  assert.deepEqual(w.queue.map((t) => t.title), ["A", "New", "B"]);
  near(audio.currentTime, 10.1);
});

test("the buttons speak for everyone, and name the song they mean", async () => {
  const { w, audio, jam, state } = rig();
  jam.enter(state());
  jam.toggle(); jam.next(); jam.previous(); jam.seek(42); jam.ended(); jam.playAt(2); jam.move(2, 1); jam.remove(1);
  assert.deepEqual(w.acts.map((a) => JSON.parse(JSON.stringify(a[1]))), [{ type: "pause" }, { type: "next", item: 1 }, { type: "previous", item: 1 },
    { type: "seek", position_ms: 42000 }, { type: "ended", item: 1 }, { type: "play", item: 3 }, { type: "move", item: 3, to: 1 }, { type: "remove", item: 2 }]);
  assert.equal(audio.paused, false, "the pause waits for the server's word");
});

test("a guest without control can still pause their own speaker, and catches up", () => {
  const { w, audio, jam, state, tick } = rig();
  jam.enter(state({ can_control: false }));
  jam.toggle();
  assert.equal(audio.paused, true);
  tick(5000);
  assert.equal(audio.paused, true, "nothing starts it again behind their back");
  jam.toggle();
  assert.equal(audio.paused, false);
  near(audio.currentTime, 15);
  assert.equal(w.acts.length, 0);
});

test("a pause from outside (headphones, a call) stays until they press play", () => {
  const { audio, jam, state, tick } = rig();
  jam.enter(state());
  audio.pause();
  jam.pausedOutside();
  tick();
  assert.equal(audio.paused, true);
  jam.toggle();
  assert.equal(audio.paused, false);
});

test("a browser that refuses to start asks for a tap", async () => {
  const { w, audio, jam, state } = rig();
  w.refuse = true;
  jam.enter(state({ paused: true }));
  w.answers[0].resolve(state({ rev: 2 }));
  await settle();
  assert.equal(w.blocked, true);
  w.refuse = false;
  jam.toggle();
  assert.equal(audio.paused, false);
  assert.equal(w.acts.length, 0, "that tap only starts this speaker");
});

test("a song that ended here stays silent until the next one comes, and plays again when someone starts it over", async () => {
  // A jam on a friend's server answers "it ended here" with what it heard last: the same song, at its end.
  let last;
  const polls = [], { w, audio, jam, state } = rig({ api: (url, opts = {}) => (opts.method ? Promise.resolve(last) : new Promise((resolve) => polls.push(resolve))) });
  const tell = async (more) => { polls.at(-1)(state({ server_now_ms: w.now, ...more })); await settle(); };
  const atTheEnd = async (early = 0) => { Object.assign(audio, { currentTime: 200, paused: true }); last = state({ rev: jam.state.rev, position_ms: 200000 - early, server_now_ms: w.now }); await jam.ended(); };
  jam.enter(state({ position_ms: 195000, server_now_ms: w.now }));
  await atTheEnd();
  assert.equal(audio.paused, true, "the answer names the song that is over");
  await atTheEnd(1000);
  assert.equal(audio.paused, true, "also when this speaker was a second ahead of the others");
  await tell({ rev: 3, position_ms: 200500, queue: [item(1, "A"), item(9, "New")] });
  assert.equal(audio.paused, true, "someone added a song");
  await tell({ rev: 4, position_ms: 0 });
  assert.deepEqual([audio.paused, audio.currentTime], [false, 0], "Previous: it starts over");
  await atTheEnd();
  jam.hold();
  jam.toggle();
  assert.equal(audio.paused, true, "Catch up has nothing left to play either");
  await tell({ rev: 5, index: 1, position_ms: 0 });
  assert.deepEqual([w.loads.at(-1)[0], audio.paused], ["B", false]);
});

test("Pause stops this speaker when the server gives no answer, or says no", async () => {
  for (const err of [new TypeError("Failed to fetch"), Object.assign(new Error("The Backrooms didn't answer"), { status: 502 }), Object.assign(new Error("Only the host"), { status: 403 })]) {
    const { audio, jam, state, tick, w } = rig({ api: (url, opts = {}) => (opts.method ? Promise.reject(err) : new Promise(() => {})) });
    jam.enter(state());
    await assert.rejects(jam.toggle(), err, "the reason is still said");
    assert.deepEqual([audio.paused, jam.held, w.shown.paused], [true, true, false], "paused on this device");
    tick(5000);
    jam.toggle();
    assert.equal(audio.paused, false);
    near(audio.currentTime, 15);
    await assert.rejects(jam.toggle(), err, "and Pause works again");
    assert.equal(audio.paused, true);
  }
});

test("Pause stops this speaker after two seconds when no answer comes, and a late one still counts for everyone", async () => {
  let answer, w, audio, jam, state;  // a computer that sleeps, or a dead tunnel, refuses nothing: the request just stays open
  const pressPause = () => {
    ({ w, audio, jam, state } = rig({ api: (url, opts = {}) => new Promise((resolve) => { if (opts.method) answer = resolve; else w.answers.push({ resolve }); }) }));
    jam.enter(state());
    return jam.toggle();
  };
  const twoSeconds = () => { const due = w.timers.at(-1); assert.equal(due && due.ms, 2000, "it waits two seconds"); due.fn(); };
  const goesOn = async () => { w.answers.at(-1).resolve(state({ rev: 3 })); await settle(); return [audio.paused, jam.held]; };
  pressPause();
  assert.equal(audio.paused, false);
  twoSeconds();
  assert.deepEqual([audio.paused, jam.held, w.shown.paused], [true, true, false], "paused on this device");
  answer(state({ rev: 2, paused: true }));
  await settle();
  assert.deepEqual([audio.paused, jam.held], [true, false], "paused for everyone after all");
  assert.deepEqual(await goesOn(), [false, false], "so it goes on with everyone");
  pressPause();
  answer(state({ rev: 2, paused: true }));
  await settle();
  assert.deepEqual(await goesOn(), [false, false]);
  twoSeconds();
  assert.equal(audio.paused, false, "answered in time: nothing is left to run out");
  const asked = pressPause();
  twoSeconds();
  jam.toggle();
  answer(Promise.reject(new TypeError("Failed to fetch")));  // a minute later the browser gives up
  await assert.rejects(asked);
  assert.equal(audio.paused, false, "Play was pressed since");
});

test("Pause pressed twice while no answer comes stops the sound once: Play after it plays on", () => {
  const { w, audio, jam, state } = rig({ api: () => new Promise(() => {}) });
  jam.enter(state());
  jam.toggle();
  jam.toggle();
  const [first, ...more] = w.timers.filter((t) => t.ms === 2000);
  first.fn();
  assert.equal(audio.paused, true, "two seconds after the first press");
  jam.toggle();
  more.forEach((t) => t.fn());
  assert.equal(audio.paused, false);
  jam.toggle();
  assert.notEqual(w.timers.at(-1), first);
  w.timers.at(-1).fn();
  assert.equal(audio.paused, true, "and Pause works again");
});

test("no answer: the music plays on and it asks again, more slowly each time", async () => {
  const { w, audio, jam, state } = rig();
  jam.enter(state());
  for (const wait of [1000, 2000, 4000, 8000, 15000, 15000]) {
    w.answers.at(-1).reject(new TypeError("offline"));
    await settle();
    assert.equal(w.timers.at(-1).ms, wait);
    assert.equal(audio.paused, false);
    w.timers.at(-1).fn();
    await settle();
  }
  w.answers.at(-1).resolve(state({ rev: 3 }));
  await settle();
  assert.equal(jam.on, true);
});

test("the end: following stops, the song plays on, and the reason is said once", async () => {
  const { w, audio, jam, state } = rig();
  jam.enter(state());
  audio.playbackRate = 1.04;
  w.answers[0].resolve(state({ rev: 9, state: "ended", reason: "host_left" }));
  await settle();
  assert.equal(w.over, "host_left");
  assert.deepEqual([jam.on, audio.paused, audio.playbackRate, w.second], [false, false, 1, null]);
  for (const status of [404, 403]) {  // gone, or the owner of the server no longer lets them use jams
    const again = rig();
    again.jam.enter(again.state());
    again.w.answers[0].reject(Object.assign(new Error("no"), { status }));
    await settle();
    assert.deepEqual([again.jam.on, again.w.over], [false, "lost"], `${status}`);
  }
});

test("starting a jam from the song already playing leaves the sound alone", () => {
  const { w, audio, jam, state } = rig({ has: (t) => t.title === "A" });
  audio.paused = false;
  audio.currentTime = 10.2;
  jam.enter(state());
  assert.equal(w.loads.length, 0);
  near(audio.currentTime, 10.2);
  assert.deepEqual(w.queue.map((t) => t.title), ["A", "B", "C"]);
});

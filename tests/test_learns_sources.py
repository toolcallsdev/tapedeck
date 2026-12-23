"""The feed and Autoplay learn which kind of pick a listener finishes. Every listener here is invented."""
import random
import sqlite3

import pytest
from starlette.testclient import TestClient
from test_encrypted_history import lock, on_disk, person, play, sign_in

from tapedeck import genius, service
from tapedeck.genius import build, trust
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
FAV = {"video_id": "likedSong01", "title": "Liked", "artists": ["Fav"], "artist_id": "UCfav"}
Pool = genius._Pool
H = {"Authorization": f"Bearer {OWNER}"}


@pytest.fixture
def client(deck_env, monkeypatch):
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c


def heard(store, via, finished, skipped, start=0):
    """`via`: what suggested these made-up songs."""
    for i in range(finished + skipped):
        t = {"video_id": f"{via[:3]}x{start + i:07d}", "title": f"{via} {start + i}", "artists": [f"{via} artist {start + i}"]}
        store.add_event(t, "finish" if i < finished else "skip", via=via)


def test_what_a_listener_finishes_counts_more_and_what_they_skip_less():
    weight = trust({"artist": {"finish": 30, "skip": 5}, "radio": {"finish": 5, "skip": 30}})
    assert 1.0 < weight["artist"] <= 1.3 and 0.7 <= weight["radio"] < 1.0
    assert trust({}) == {} and trust({"radio": {"play": 9}}) == {}
    assert abs(trust({"radio": {"finish": 1}, "artist": {"skip": 1}})["artist"] - 1) < 0.15  # one skip isn't a verdict
    assert trust({"radio": {"finish": 40, "skip": 40}}) == {"radio": 1.0}  # nothing to compare it with


def order(store, ytm):
    feed = build(store, ytm, set(), random.Random(1))
    return [t["video_id"] for t in feed["shelves"][0]["items"]], feed


def test_what_works_is_ranked_higher(tmp_path, deck_env, monkeypatch):
    pools = []
    monkeypatch.setattr(genius, "_Pool", lambda trusted: pools.append(pool := Pool(trusted)) or pool)
    for name, artist, radio in (("a.db", (30, 2), (2, 30)), ("b.db", (2, 30), (30, 2))):
        s = Store(tmp_path / name)
        s.add_event(FAV, "finish")
        heard(s, "artist", *artist)
        heard(s, "radio", *radio)
        ids, feed = order(s, deck_env)
        assert set(feed["via"]) >= set(ids)  # every quick pick says why it is there
    firsts = []
    for used in pools:
        pool = Pool(used.trusted)
        mix, radio = ({"video_id": v, "title": v, "artists": [v]} for v in ("fromMix0001", "fromRadio01"))
        pool.add("artist:UC1", [mix])
        pool.add("radio:x", [radio])
        assert pool.via("fromMix0001") == "artist"
        firsts.append(genius._Ranker(pool, {}, {"artists": {}}, {}).order([radio, mix])[0]["title"])
    assert firsts == ["fromMix0001", "fromRadio01"]


def test_without_labels_nothing_changes(tmp_path, deck_env, monkeypatch):
    s = Store(tmp_path / "g.db")
    s.add_event(FAV, "finish")
    for i in range(12):
        s.add_event({"video_id": f"plainsong{i:02d}", "title": f"S{i}", "artists": [f"A{i}"]}, "finish" if i % 3 else "skip")
    now = order(s, deck_env)[0]
    monkeypatch.setattr(genius, "trust", lambda via: {})
    assert now == order(s, deck_env)[0]


def test_a_play_remembers_what_suggested_it_and_agents_never_hear(client):
    vid = client.get("/api/autoplay/seedSong001?limit=6", headers=H).json()[0]["video_id"]
    song = {"video_id": vid, "title": "T", "artists": ["A"]}
    for track in (song, {**song, "video_id": "searched001"}):
        assert client.post("/api/events", json={"track": track, "event": "finish"}, headers=H).status_code == 200
    rows = dict(Store().db.execute("SELECT video_id, via FROM events").fetchall())
    assert rows[vid] and rows["searched001"] is None
    for who in (OWNER, AGENT):
        for path in ("/api/history", "/api/feed", "/api/autoplay/seedSong002"):
            r = client.get(path, headers={"Authorization": f"Bearer {who}"})
            assert '"via"' not in r.text, (who, path)


def test_the_feed_teaches_too(client):
    client.post("/api/events", json={"track": FAV, "event": "finish"}, headers=H)
    client.post("/api/events", json={"track": FAV, "event": "like"}, headers=H)
    mix = next(s for s in client.get("/api/feed?refresh=1", headers=H).json()["shelves"] if s["id"] == "genius-mix")
    vid = mix["items"][0]["video_id"]
    client.post("/api/events", json={"track": mix["items"][0], "event": "skip"}, headers=H)
    assert Store().db.execute("SELECT via FROM events WHERE video_id=?", (vid,)).fetchone()[0]


def test_an_encrypted_history_keeps_the_reason_sealed(client, tmp_path):
    person()
    sara = sign_in(client)
    def suggested(video_id):
        service.default_runtime().feeds.suggest("sara", {video_id: "spotify-pick"})
        for event in ("finish", "finish"):  # the second time they chose it themselves
            play(client, sara, {"video_id": video_id, "title": video_id, "artists": ["A"]}, event)
    def learned():
        return Store(account="sara", key=Store().signed_in(sara)[1]).history_summary()["via"]
    suggested("beforeLock1")
    lock(client, sara)
    assert learned() == {"spotify-pick": {"finish": 1}}
    suggested("afterLock01")
    assert learned() == {"spotify-pick": {"finish": 2}}
    assert on_disk(tmp_path, ["spotify-pick"]) == {}
    lock(client, sara, on=False)
    assert learned() == {"spotify-pick": {"finish": 2}}


def test_an_older_database_gets_the_column(tmp_path):
    new, old = Store(tmp_path / "new.db"), sqlite3.connect(tmp_path / "old.db")
    new.add_event(FAV, "finish")
    new.db.backup(old)
    old.execute("ALTER TABLE events DROP COLUMN via")
    old.commit()
    old.close()
    s = Store(tmp_path / "old.db")
    s.add_event({**FAV, "video_id": "likedSong02"}, "finish", via="radio")
    assert s.history_summary()["via"] == {"radio": {"finish": 1}}

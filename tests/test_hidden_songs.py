"""What the owner hides from "AI agents and friends", or keeps from agents with a switch, stays hidden in every answer that
has it: the Downloads page, the marks on search results and the list of downloads."""
import json
import queue
import re
import time
from functools import partial
from pathlib import Path

import pytest
from social_kit import World, now, song

from tapedeck import service, spotify
from tapedeck.library import Log
from tapedeck.models import Track
from tapedeck.store import Store

HIDDEN, OPEN = "searchAAAAA", "searchBBBBB"  # what the fake catalog finds for every search


def downloaded(actor, *songs, label="A download", **job):
    """A finished download of these (video id, artist)."""
    log = Log()
    n = log.new_job(label, actor=actor)
    for vid, artist in songs:
        log.add(n, vid, None, Path(f"/music/{artist}/{vid}.m4a"), {"title": f"Song {vid}", "artist": artist, "album": "Album"})
    log.update_job(n, **{"status": "done", "total": len(songs), "done": len(songs), **job})
    log.close()
    return n


def library(person):
    return {r["video_id"] for r in person.ok("GET", "/api/library")}


def marked(person, mark):
    return {t["video_id"] for t in person.ok("GET", "/api/search?q=hi") if t[mark]}


@pytest.fixture
def world(deck_env, monkeypatch):
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)  # it asks the real YouTube
    return World()


def test_a_hidden_song_the_owner_downloaded_is_not_in_anyone_elses_library(world):
    downloaded("owner", (HIDDEN, "Private Person"), (OPEN, "Public Person"))
    downloaded("agent", ("fromAnAgent", "Private Person"))
    downloaded("omar", ("omarsOwnOne", "Private Person"))
    assert library(world.sara) == {HIDDEN, OPEN, "fromAnAgent", "omarsOwnOne"}, "the library is shared"
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Private Person"})
    assert library(world.owner) == {HIDDEN, OPEN, "fromAnAgent", "omarsOwnOne"}
    assert library(world.sara) == {OPEN, "omarsOwnOne"}, "what someone else downloaded is not the owner's to hide"
    # nothing else says that it is there
    assert marked(world.owner, "owned") == {HIDDEN, OPEN} and marked(world.sara, "owned") == {OPEN}
    assert world.sara.ok("GET", "/api/status")["downloads"] == 2 and world.owner.ok("GET", "/api/status")["downloads"] == 4


def test_one_search_goes_through_the_library_once_to_mark_what_is_owned(world, deck_env, monkeypatch):
    downloaded("owner", (HIDDEN, "Private Person"), (OPEN, "Public Person"))
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Private Person"})
    found = {"songs": deck_env.search("hi"), "albums": [Track(title="An album", kind="album")], "artists": [], "playlists": []}
    monkeypatch.setattr(deck_env, "search_all", lambda q: found, raising=False)
    read, files = [], Log.files
    monkeypatch.setattr(Log, "files", lambda self, n=200: read.append(n) or files(self, n))
    songs = world.sara.ok("GET", "/api/search?q=hi&kind=all")["songs"]
    assert [t["owned"] for t in songs] == [False, True] and len(read) == 1


def test_someone_who_downloads_a_song_the_owner_has_and_hides_gets_it_like_any_other(world, tmp_path, monkeypatch):
    monkeypatch.setattr(service, "_ensure_worker", lambda: None)
    monkeypatch.setattr(service, "_jobs", queue.Queue())  # without what other tests left waiting
    (tmp_path / "song.m4a").write_bytes(b"x")
    log = Log()
    log.add(log.new_job("A download"), HIDDEN, None, tmp_path / "song.m4a", {"title": "Song", "artist": "Private Person"})
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Private Person"})
    job = world.sara.ok("POST", "/api/downloads", {"items": [{"video_id": HIDDEN}]})["id"]
    service._jobs.put((None, None))
    service._work()
    assert [(j["id"], j["status"]) for j in world.sara.ok("GET", "/api/jobs")] == [(job, "done")]
    assert library(world.sara) == marked(world.sara, "owned") == {HIDDEN}
    assert library(world.omar) == set() and library(world.agent) == set(), "only for the one who asked"


@pytest.mark.parametrize("perm,mark", [("likes", "liked"), ("library", "owned")])
def test_an_agent_kept_from_the_likes_or_the_library_finds_no_marks_of_them(world, perm, mark):
    def seen(person):
        feed = [t for s in person.ok("GET", "/api/feed")["shelves"] for t in s["items"]]
        songs = [*person.ok("GET", "/api/search?q=hi"), person.ok("GET", f"/api/track/{OPEN}"), *feed]
        return {t["video_id"] for t in songs if t.get(mark)}

    trending = "trend000000"  # in the feed both of them have now
    assert seen(world.owner) == seen(world.agent) == set()
    downloaded("owner", (OPEN, "Public Person"), (trending, "Star0"))
    for vid in (OPEN, trending):
        world.owner.ok("POST", "/api/events", {"track": {**song("a"), "video_id": vid}, "event": "like"})
    assert seen(world.agent) == {OPEN, trending}
    world.owner.ok("PUT", "/api/permissions", {perm: False})
    assert seen(world.owner) == {OPEN, trending}, "the owner still sees their own"
    assert seen(world.agent) == set()
    if perm == "library":  # nor does the list of likes, which it may still read
        assert [t["owned"] for t in world.agent.ok("GET", "/api/likes")] == [False, False]


@pytest.mark.parametrize("why", ["it was there already", "it failed"])
def test_an_agent_doesnt_get_the_name_of_a_hidden_song_that_a_download_left_no_file_of(world, why):
    """A download without a name of its own is called after its first song."""
    world.owner.ok("POST", "/api/private", {"kind": "song", "key": HIDDEN})
    failed = {"done": 1, "failed": 1} if why == "it failed" else {}
    downloaded("owner", (OPEN, "Public Person"), label=f"song {HIDDEN} (+1)", **{"total": 2, "done": 2, **failed})
    downloaded("owner", ("anOpenSong1", "Public Person"), label="An open song")
    assert [j["label"] for j in world.agent.ok("GET", "/api/jobs")] == ["An open song"]


def test_an_agent_still_sees_a_download_with_a_failed_song_when_nothing_is_hidden(world):
    downloaded("owner", (OPEN, "Public Person"), label="An album", total=2, failed=1)
    assert [j["label"] for j in world.agent.ok("GET", "/api/jobs")] == ["An album"]


def test_only_your_own_downloads_carry_their_number(world):
    """The admin pages list the owner's private download by number: a song with that number would say what was in it."""
    Store().set_role("omar", "admin")
    private = downloaded("owner", (HIDDEN, "Private Person"), (OPEN, "Public Person"))
    omars = downloaded("omar", ("omarsOwnOne", "Someone"))
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Private Person"})
    assert [j["id"] for j in world.omar.ok("GET", "/api/admin/jobs")["jobs"] if j["private"]] == [private]

    def numbers(person):
        return {r["video_id"]: r.get("job") for r in person.ok("GET", "/api/library")}

    assert numbers(world.omar) == {OPEN: None, "omarsOwnOne": omars}
    assert numbers(world.sara) == {OPEN: None, "omarsOwnOne": None}
    assert numbers(world.owner) == {HIDDEN: private, OPEN: private, "omarsOwnOne": omars}, "the owner may undo any"


@pytest.mark.parametrize("app,row", [
    ("player/ui/src/view/settings.rs", r'\(icon::\w+, ("[^"]*", "[^"]*"), Permission::(\w+)\)'),
    ("ios/Tapedeck/Sources/Pages/AgentPermissions.swift", r'Row\(symbol: "[^"]*", (title: "[^"]*", line: "[^"]*"), which: \.(\w+)\)'),
    ("src/tapedeck/web/settings.js", r'\["(?=(?:library|feed|likes|jobs)", ("[^"]*", "[^"]*"))(\w+)"'),
], ids=["desktop", "iphone", "web"])
def test_the_switch_that_names_your_top_artists_is_the_one_that_keeps_agents_from_them(world, app, row):
    switches = re.findall(row, (Path(__file__).resolve().parents[1] / app).read_text(encoding="utf-8"))
    assert len(switches) >= 4, "the rows of the page look different now: fix the pattern"
    world.owner.ok("POST", "/api/events", {"track": song("a"), "event": "finish"})
    assert [a["name"] for a in world.agent.ok("GET", "/api/taste")] == ["Artist A"]
    [named] = [perm.lower() for words, perm in switches if "top artists" in words]
    world.owner.ok("PUT", "/api/permissions", {named: False})
    assert world.agent("GET", "/api/taste").status_code == 403, f"turning off {named!r} did not"


SNOW = song("s", "First Snow", "Ada Lane")  # as Search finds it: its rows don't name the album
DIARY = {"kind": "album", "key": "MPREb_winterdiary", "ref": "Winter Diary", "label": "Winter Diary"}


@pytest.fixture
def diary(deck_env, monkeypatch):
    """The album SNOW is on, as YouTube Music has it."""
    monkeypatch.setattr(deck_env, "album", lambda aid: {"title": "Winter Diary", "artists": [{"name": "Ada Lane"}]}, raising=False)
    tracks = [Track.from_dict({**SNOW, "album": "Winter Diary", "album_id": DIARY["key"]})]
    monkeypatch.setattr(deck_env, "album_tracks", lambda aid: tracks, raising=False)
    return deck_env


def listen(world, track):
    for event in ("play", "finish", "like"):
        world.owner.ok("POST", "/api/events", {"track": track, "event": event})


def named(world):
    """Where an agent can read the song's name or its artist's."""
    return [at for at in ("likes", "taste", "feed") if re.search("First Snow|Ada Lane", json.dumps(world.agent.ok("GET", f"/api/{at}")))]


def soon(done):
    for _ in range(500):
        if done():
            return True
        time.sleep(0.01)
    return False


def test_a_hidden_album_takes_its_songs_from_search_with_it(world, diary):
    world.social.jams.spawn = lambda work: None  # no Autoplay in the jam
    listen(world, SNOW)
    pid = world.owner.ok("POST", "/api/my/playlists", {"name": "Mix"})["id"]
    for i, t in enumerate((SNOW, song("b"))):
        world.owner.ok("POST", f"/api/playlists/{pid}/items", {"track": t, "slot": i})
    world.owner.ok("PUT", f"/api/social/playlists/{pid}/people/sara", {"role": "viewer"})

    def shared():
        return [i["track"]["title"] for i in world.sara.ok("GET", f"/api/my/playlists/{pid}")["items"]]

    assert named(world) == ["likes", "taste", "feed"] and shared() == ["First Snow", "Song B"]
    rule = world.owner.ok("POST", "/api/private", DIARY)
    assert named(world) == [] and shared() == ["Song B"]
    assert world.owner.ok("GET", "/api/private") == world.owner.ok("GET", "/api/export")["private_rules"] == [rule]
    jam = world.owner.ok("POST", "/api/jams", {"queue": [SNOW, song("b")], "index": 0, "position_ms": 0, "paused": False})
    assert ([q["track"]["title"] for q in jam["queue"]], jam["left_out"]) == (["Song B"], 1)
    world.owner.ok("DELETE", f"/api/private/{rule['id']}")
    assert named(world) == ["likes", "taste", "feed"] and shared() == ["First Snow", "Song B"]
    assert Store().db.execute("SELECT COUNT(*) FROM private_songs").fetchone()[0] == 0


def test_the_songs_of_a_hidden_album_are_asked_for_until_they_are_known(world, diary, monkeypatch):
    listen(world, SNOW)
    asked, answer = [], diary.album_tracks
    monkeypatch.setattr(diary, "album_tracks", lambda aid: asked.append(aid) or 1 / 0)
    world.owner.ok("POST", "/api/private", DIARY)
    assert "likes" in named(world)
    monkeypatch.setattr(service, "learn_hidden_albums", partial(service.learn_hidden_albums, every=0.01))

    with world.client:  # the server starts, and YouTube Music still doesn't answer
        assert soon(lambda: len(asked) > 2)
        monkeypatch.setattr(diary, "album_tracks", answer)
        assert soon(lambda: named(world) == [])


def test_a_song_of_a_hidden_spotify_album_that_got_no_answer_is_asked_for_again(world, deck_env, monkeypatch):
    """Its songs are looked up on YouTube Music one by one, so a part of them can fail."""
    on_it = [Track(title=f"Song {i}", artists=["Ada Lane"], album="Winter Diary", spotify_id=f"sp{i}") for i in range(51)]
    monkeypatch.setattr(spotify, "fetch", lambda url: ("Winter Diary", [Track.from_dict(t.to_dict()) for t in on_it], False))
    down, answer = {"Song 1"}, deck_env.match
    monkeypatch.setattr(deck_env, "match", lambda t: 1 / 0 if t.title in down else answer(t))
    for t in (on_it[0], on_it[1], on_it[50]):
        found = {**song("s", t.title, "Ada Lane"), "video_id": answer(t).video_id}  # as Search finds it
        world.owner.ok("POST", "/api/events", {"track": found, "event": "like"})

    def liked():
        return [t["title"] for t in world.agent.ok("GET", "/api/likes")]

    album = {"kind": "album", "key": "spotify:album:2222222222222222222222", "ref": "Winter Diary", "label": "Winter Diary"}
    world.owner.ok("POST", "/api/private", album)
    assert liked() == ["Song 1"], "the others don't wait for it"
    looked, learn = [], service.Deck._learn_songs
    monkeypatch.setattr(service.Deck, "_learn_songs", lambda self, rule: looked.append(rule["id"]) or learn(self, rule))
    monkeypatch.setattr(service, "learn_hidden_albums", partial(service.learn_hidden_albums, every=0.01))
    with world.client:  # the server starts, and YouTube Music still doesn't answer for that one
        assert soon(lambda: len(looked) > 2) and liked() == ["Song 1"]
        down.clear()
        assert soon(lambda: liked() == [])
        time.sleep(0.1)  # a look-up that was under way
        n = len(looked)
        time.sleep(0.1)
        assert len(looked) == n, "all of them are known: nothing is left to ask"


def test_a_friend_who_looks_before_the_songs_of_a_hidden_album_are_known_doesnt_keep_seeing_them(world, diary, monkeypatch):
    """The song's own page names another album than the hidden one, so only the look-up tells that it is on it."""
    single = {"name": "First Snow (Single)", "id": "MPREb_firstsnow"}
    row = {"videoId": SNOW["video_id"], "title": "First Snow", "artists": [{"name": "Ada Lane"}], "album": single}
    monkeypatch.setattr(diary, "song_row", lambda vid: row, raising=False)

    def seen():
        return [f["track"]["title"] for f in world.sara.ok("GET", "/api/social/friends")["friends"]]

    before, answer = [], diary.album_tracks
    monkeypatch.setattr(diary, "album_tracks", lambda aid: before.append(seen()) or answer(aid))
    world.owner.ok("PUT", "/api/social/settings", {"share_listening": True})
    listen(world, SNOW)
    world.owner.ok("POST", "/api/social/now", now(SNOW))
    world.owner.ok("POST", "/api/private", DIARY)
    assert before == [["First Snow"]] and seen() == []


def test_a_song_an_agent_downloaded_doesnt_tell_it_what_the_owner_does_with_it(world, deck_env, monkeypatch):
    monkeypatch.setattr(deck_env, "search", lambda q, limit=10: [Track.from_dict(SNOW)])
    Log().ask(downloaded("agent", (SNOW["video_id"], "Ada Lane")), [SNOW["video_id"]])
    listen(world, SNOW)
    assert named(world) == ["likes", "taste", "feed"] and marked(world.agent, "liked") == {SNOW["video_id"]}
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Ada Lane"})
    assert named(world) == [] and marked(world.agent, "liked") == set()
    assert library(world.agent) == marked(world.agent, "owned") == {SNOW["video_id"]}, "its own download is still there"

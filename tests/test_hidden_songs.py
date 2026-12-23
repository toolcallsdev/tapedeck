"""What the owner hides from "AI agents and friends", or keeps from agents with a switch, stays hidden in every answer that
has it: the Downloads page, the marks on search results and the list of downloads."""
import queue
import re
from pathlib import Path

import pytest
from social_kit import World, song

from tapedeck import service
from tapedeck.library import Log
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
def world(deck_env):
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

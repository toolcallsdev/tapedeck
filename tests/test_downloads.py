"""Downloads from the request to the file on the disk: the worker, the tags and the record of what was saved. Only
YouTube is made up."""
import os
import re
import struct
from pathlib import Path
from types import SimpleNamespace

import pytest
import requests
from mutagen.mp4 import MP4
from social_kit import World
from ytmusicapi.continuations import get_continuations_2025

from tapedeck import cli, config, importer, library, service, spotify
from tapedeck.models import Track
from tapedeck.ytm import YTM

A, B, C = "aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"


def m4a() -> bytes:
    """The smallest file that takes .m4a tags, so they are really written and read."""
    def atom(name, *inside):
        data = b"".join(inside)
        return struct.pack(">I4s", 8 + len(data), name) + data
    sound = atom(b"mdia", atom(b"mdhd", struct.pack(">6I", 0, 0, 0, 44100, 44100, 0)),
                 atom(b"hdlr", bytes(8) + b"soun" + bytes(13)))
    return atom(b"ftyp", b"M4A " + bytes(4)) + atom(b"moov", atom(b"trak", sound))


@pytest.fixture
def songs(deck_env, monkeypatch):
    """id → the song YouTube Music has, or the error it answers with; any other id is a song of its own."""
    known = {}

    def song(video_id):
        found = known.get(video_id) or Track(title=f"Song {video_id[0]}", artists=["Band"], video_id=video_id)
        if isinstance(found, Exception):
            raise found
        return found

    def fetch_audio(video_id, workdir):
        f = workdir / f"{video_id}.m4a"
        f.write_bytes(m4a())
        return f, {}

    monkeypatch.setattr(deck_env, "song", song)
    monkeypatch.setattr(deck_env, "meta", lambda t: YTM.meta(deck_env, t))
    monkeypatch.setattr(library, "fetch_audio", fetch_audio)
    monkeypatch.setattr(library, "fetch_cover", lambda url: None)
    monkeypatch.setattr(config, "pause", lambda: None)
    monkeypatch.setattr(service, "_ensure_worker", lambda: None)  # jobs are queued; the test runs the worker itself
    monkeypatch.setattr(service, "resolve_stream", lambda video_id: f"https://upstream.invalid/{video_id}")
    return known


def work():
    service._jobs.put((None, None))
    service._work()


def get(deck, *items) -> dict:
    """The job that downloaded these ids (or items), after it ended."""
    job = deck.enqueue([{"video_id": i} if isinstance(i, str) else i for i in items], "A list")["id"]
    work()
    return deck.log.job(job)


@pytest.mark.parametrize("problem", [LookupError("YouTube Music has no track with id bbbbbbbbbbb"),
                                     requests.ConnectionError("timed out")], ids=["taken down", "one lookup fails"])
def test_a_song_that_cannot_be_looked_up_does_not_stop_the_others(songs, problem):
    songs[B] = problem
    deck = service.Deck("owner")
    job = get(deck, A, B, C)
    assert deck.log.owned() == {A, C}
    assert (job["status"], job["total"], job["done"], job["failed"], job["error"]) == ("done", 3, 2, 1, str(problem))
    job = get(deck, B)
    assert (job["status"], job["done"], job["failed"], job["error"]) == ("failed", 0, 1, str(problem))


def test_each_song_is_saved_before_the_next_one_is_looked_up(songs, deck_env, monkeypatch):
    """5,000 lookups take 20 minutes or more: a job that made them all first showed nothing, and a restart lost them."""
    songs[B] = LookupError("gone")
    look_up, fetch, seen = deck_env.song, library.fetch_audio, []
    deck = service.Deck("owner")

    def fetching(video_id, workdir):
        job = deck.log.jobs()[0]
        seen.append((f"save {video_id[0]}", job["total"], job["done"], job["failed"]))
        if video_id == C:
            raise RuntimeError("no sound")
        return fetch(video_id, workdir)

    monkeypatch.setattr(deck_env, "song", lambda video_id: seen.append(video_id[0]) or look_up(video_id))
    monkeypatch.setattr(library, "fetch_audio", fetching)
    monkeypatch.setattr(config, "pause", lambda: seen.append("pause"))
    job = get(deck, A, B, C, "ddddddddddd", "eeeeeeeeeee")
    # The pause after "b": without the internet every lookup fails at once, and a list would be used up in minutes
    assert seen == ["a", ("save a", 5, 0, 0), "b", "pause", "c", "pause", ("save c", 5, 1, 1), "d", "pause", ("save d", 5, 1, 2),
                    "e", "pause", ("save e", 5, 2, 2)]
    assert (job["status"], job["total"], job["done"], job["failed"]) == ("done", 5, 3, 2)
    seen.clear()
    assert (get(deck, B)["status"], seen) == ("failed", ["b"]), "nothing comes after it, so it is said at once"


@pytest.fixture
def one_search_fails(songs, deck_env, monkeypatch):
    """A link to a Spotify playlist of four songs: two are found, one search fails and one song isn't there."""
    wanted = [Track(title=t, artists=["Band"]) for t in ("One", "Two", "Three", "Nowhere to be found")]
    monkeypatch.setattr(spotify, "fetch", lambda link: ("Mix", wanted, False))
    match = deck_env.match

    def search(want):
        if want.title == "Two":
            raise requests.ConnectionError("timed out")
        return match(want)

    monkeypatch.setattr(deck_env, "match", search)
    monkeypatch.setattr(deck_env, "album", lambda album_id: {}, raising=False)
    return "https://open.spotify.com/playlist/4444444444444444444444"


def test_a_search_that_fails_does_not_stop_the_rest_of_a_spotify_playlist(one_search_fails):
    deck = service.Deck("owner")
    job = get(deck, {"spotify": one_search_fails})
    assert {r["title"] for r in deck.library()} == {"One", "Three"}
    assert (job["status"], job["total"], job["done"], job["failed"], job["error"]) == ("done", 3, 2, 1, "timed out")


def test_a_search_that_fails_does_not_stop_the_command_line_either(one_search_fails, deck_env, monkeypatch, tmp_path, capsys):
    monkeypatch.setenv("HOME", str(tmp_path))  # not this machine's own settings
    for v in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        monkeypatch.delenv(v, raising=False)
    monkeypatch.setattr(cli, "YTM", lambda: deck_env)
    with pytest.raises(SystemExit) as end:
        cli.main(["get", one_search_fails])
    deck = service.Deck("owner")
    assert {r["title"] for r in deck.library()} == {"One", "Three"}
    job, = deck.log.jobs()
    assert (end.value.code, job["status"], job["total"], job["done"], job["failed"]) == (1, "done", 3, 2, 1)
    said = capsys.readouterr().err
    assert "✗ timed out  Two — Band" in said and "2 downloaded, 1 failed" in said
    cli.main(["search", "--spotify", one_search_fails])
    assert [t.title for t in cli.load_last()] == ["One", "Three"]


def test_two_recordings_with_the_same_names_are_both_saved(songs):
    """The clean and the explicit release of an album have the same titles and track numbers."""
    for i in (A, B):
        songs[i] = Track(title="Song", artists=["Rapper"], video_id=i, album="Album")
    deck = service.Deck("owner")
    assert [get(deck, i)["done"] for i in (A, B, B)] == [1, 1, 1]
    clean, explicit = (deck.stream_source(i)[1] for i in (A, B))
    assert [MP4(f)["\xa9cmt"] for f in (clean, explicit)] == [[f"ytm:{A}"], [f"ytm:{B}"]]
    assert [MP4(f)["\xa9nam"] for f in (clean, explicit)] == [["Song"], ["Song"]]
    assert clean.name == "Song.m4a" and set(config.library().rglob("*")) == {clean.parent.parent, clean.parent, clean, explicit}


def test_a_song_downloaded_again_after_its_file_was_lost_plays_from_the_new_file(songs, monkeypatch, tmp_path):
    deck = service.Deck("owner")
    get(deck, A)
    config.library().rename(tmp_path / "unplugged")  # the old drive is gone, and the owner picks a new folder
    (tmp_path / "new").mkdir()
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(tmp_path / "new"))
    assert deck.stream_source(A)[0] == "url"
    assert get(deck, A)["done"] == 1
    copy, = (tmp_path / "new").rglob("*.m4a")
    assert deck.stream_source(A) == ("file", copy)
    assert [r["path"] for r in deck.library()] == [str(copy)], "one song, one entry in Downloads"


@pytest.mark.skipif(not hasattr(os, "geteuid") or os.geteuid() == 0, reason="root opens everything")
def test_a_song_whose_old_folder_cannot_be_opened_is_downloaded_again(songs, monkeypatch, tmp_path):
    deck = service.Deck("owner")
    get(deck, A)
    old, new = config.library(), tmp_path / "new"
    new.mkdir()
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(new))
    old.chmod(0)
    try:
        assert get(deck, A)["status"] == "done"
        copy, = new.rglob("*.m4a")
        assert deck.stream_source(A) == ("file", copy)
    finally:
        old.chmod(0o755)


def test_the_copy_that_is_there_is_played_when_an_older_one_is_gone(songs, tmp_path):
    log, old, new = service.Deck("owner").log, tmp_path / "old.m4a", tmp_path / "new.m4a"
    for path in (old, new):
        path.write_bytes(m4a())
        log.add(log.new_job(), A, None, path)
    old.unlink()
    assert log.have(A) == new


def test_downloading_again_finds_a_file_that_was_moved_to_the_new_folder(songs, monkeypatch, tmp_path):
    deck = service.Deck("owner")
    first = get(deck, A, B)["id"]
    new = tmp_path / "bigger disk"
    config.library().rename(new)  # the owner moves the files, then picks the folder in Settings
    monkeypatch.setenv("TAPEDECK_LIBRARY", str(new))
    moved, theirs = (new / "Band" / "Singles" / f"Song {i}.m4a" for i in "ab")
    theirs.write_bytes(m4a())  # a file of their own took the place of this one
    again = get(deck, A, B)
    assert (again["status"], again["done"], again["failed"]) == ("done", 2, 0)
    assert deck.stream_source(A) == ("file", moved)
    assert deck.stream_source(B)[0] == "url"
    deck.undo(first)
    assert not moved.exists() and theirs.exists(), "undo knows the moved file, and leaves alone what Tapedeck didn't make"


def test_a_song_saved_before_the_database_was_new_is_downloaded_again_once_asked_for(songs, monkeypatch, tmp_path):
    """Remove Server and My Data keeps the music folder, and the next setup offers the same one."""
    get(service.Deck("owner"), A)
    saved, theirs = (config.library() / "Band" / "Singles" / f"Song {i}.m4a" for i in "ab")
    theirs.write_bytes(m4a())  # a file of their own, with the name this song gets
    monkeypatch.setenv("TAPEDECK_DATA", str(tmp_path / "new data"))
    deck = service.Deck("owner")
    for _ in range(2):
        job = get(deck, A, B)
        assert (job["status"], job["done"], job["failed"]) == ("done", 2, 0)
        assert [(r["video_id"], r["title"], r["job"], r["path"]) for r in deck.library()] == [(A, "Song a", None, str(saved))]
        assert deck.stream_source(A) == ("file", saved)
        assert deck.stream_source(B)[0] == "url"
        with pytest.raises(service.NotFound):  # this job didn't make the file, so it can't delete it
            deck.undo(job["id"])
    assert saved.exists() and theirs.exists()


@pytest.mark.parametrize("how", ["turned off", "deleted", "stopped, then deleted"])
@pytest.mark.parametrize("when", ["waiting", "being looked up", "running"])
def test_what_someone_is_downloading_stops_when_their_account_is_shut(songs, deck_env, monkeypatch, how, when):
    world, seen = World(), []
    step = (deck_env, "song") if when == "being looked up" else (library, "fetch_audio")
    real = getattr(*step)

    def shut():
        if how == "stopped, then deleted":
            world.owner.ok("PATCH", "/api/admin/users/sara", {"may": {"download": False}})
        if how == "turned off":
            world.owner.ok("PATCH", "/api/admin/users/sara", {"disabled": True})
        else:
            world.owner.ok("DELETE", "/api/admin/users/sara")

    def watched(video_id, *rest):
        seen.append(video_id)
        if video_id == A and when != "waiting":
            shut()
        return real(video_id, *rest)

    monkeypatch.setattr(*step, watched)
    world.sara.ok("POST", "/api/downloads", {"items": [{"video_id": i} for i in (A, B)]})
    world.omar.ok("POST", "/api/downloads", {"items": [{"video_id": C}]})
    if when == "waiting":
        shut()
    work()
    assert seen == ([C] if when == "waiting" else [A, C]), "her next song is left alone, and it is Omar's turn"
    omars, saras = world.owner.ok("GET", "/api/jobs")
    assert (omars["status"], omars["done"]) == ("done", 1)
    assert (saras["status"], saras["done"]) == ("failed", 1 if when == "running" else 0)
    assert saras["error"] == "This account was turned off or deleted"


def test_every_downloaded_song_is_listed_not_only_the_newest(deck_env):
    """Wherever the web app reads the downloads it takes the answer for all of them: the count, Find, Play, the albums."""
    owner, log = World().owner, library.Log()
    job = log.new_job("Albums", status="done")
    for i in range(1300):
        log.add(job, f"v{i:010}", None, Path(f"/music/Band/Album {i // 13}/{i}.m4a"), {"title": f"Song {i}"})
    app = (Path(service.__file__).parent / "web/app.js").read_text()
    asked = re.findall(r'"(/api/library[^"]*)"', app)
    assert len(asked) >= 4
    assert {url: len(owner.ok("GET", url)) for url in asked} == dict.fromkeys(asked, 1300)


class LongPlaylist:
    """A playlist of `n` songs that YouTube Music sends a hundred at a time, read by ytmusicapi's own paging."""

    def __init__(self, n):
        self.rows = [{"videoId": f"v{i:010}", "title": f"Song {i}", "artists": [{"name": "Band"}]} for i in range(n)]

    def page(self, start):
        more = {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": str(start + 100)}}}}
        return self.rows[start:start + 100] + ([more] if start + 100 < len(self.rows) else [])

    def get_playlist(self, playlist_id, limit=100):
        def ask(body):
            return {"onResponseReceivedActions": [{"appendContinuationItemsAction": {
                "continuationItems": self.page(int(body["continuation"]))}}]}

        def songs(items):
            return [r for r in items if "videoId" in r]

        first = self.page(0)
        return {"title": "Long", "trackCount": len(self.rows),
                "tracks": songs(first) + get_continuations_2025({"contents": first}, limit, ask, songs)}


def test_a_long_playlist_is_shown_and_downloaded_to_its_last_song(songs, deck_env, monkeypatch):
    ytm = YTM(gap=0)
    ytm.api = LongPlaylist(450)
    monkeypatch.setattr(deck_env, "playlist_tracks", ytm.playlist_tracks, raising=False)
    deck, every = service.Deck("owner"), {r["videoId"] for r in ytm.api.rows}
    job = get(deck, {"playlist_id": "PLlong"})
    assert (job["status"], job["total"], job["done"]) == ("done", 450, 450)
    assert deck.log.owned() == every
    assert {t["video_id"] for t in deck.playlist("PLlong")["tracks"]} == every, "its page has the songs it downloads"
    ytm.api = LongPlaylist(1450)
    assert len(deck.playlist("PLlonger")["tracks"]) == importer.IMPORT_LIMIT, "a page stops where an import does"


def test_undo_is_offered_only_where_a_download_added_files(songs):
    """A song that was there already counts as done, but it isn't this download's to delete."""
    world, deck = World(), service.Deck("owner")
    new, mixed, nothing = (get(deck, *ids)["id"] for ids in ((A,), (A, B), (A,)))
    jobs = {j["id"]: j for j in world.owner.ok("GET", "/api/jobs")}
    assert {i: (j["done"], j["added"]) for i, j in jobs.items()} == {new: (1, 1), mixed: (2, 1), nothing: (1, 0)}
    everyones = {j["id"]: (j["added"], j["can_undo"]) for j in world.owner.ok("GET", "/api/admin/jobs")["jobs"]}
    assert everyones == {new: (1, True), mixed: (1, True), nothing: (0, False)}
    assert not any("added" in j for j in world.agent.ok("GET", "/api/jobs")), "it would tell an agent what the owner had"
    assert world.owner.ok("POST", f"/api/jobs/{mixed}/undo") == {"removed": 1}
    assert world.owner.refused("POST", f"/api/jobs/{nothing}/undo")[0] == 404


def test_a_download_started_with_ids_only_is_listed_by_name(songs, deck_env, monkeypatch):
    """The Mac, Windows, Linux and iPhone apps send no names."""
    hits = [Track(title=t, artists=["Band"], video_id=i, album="Greatest Hits") for t, i in (("One", A), ("Two", B))]
    songs.update({t.video_id: t for t in hits}, ddddddddddd=LookupError("gone"))
    monkeypatch.setattr(deck_env, "album_tracks", lambda i: hits, raising=False)
    monkeypatch.setattr(deck_env, "playlist_tracks", lambda i, limit=100: ({"title": "Road Trip"}, hits), raising=False)
    monkeypatch.setattr(spotify, "fetch", lambda link: ("Today's Top Hits", [Track(title="One", artists=["Band"])], False))
    monkeypatch.setattr(deck_env, "album", lambda i: {}, raising=False)
    owner, spotify_id = World().owner, "4" * 22

    def listed(*items, **label):
        owner.ok("POST", "/api/downloads", {"items": items, **label})
        work()
        return owner.ok("GET", "/api/jobs?limit=1")[0]["label"]

    assert listed({"video_id": A}) == "One — Band"
    assert listed({"video_id": A}, {"video_id": B}) == "One — Band (+1)"
    assert listed({"video_id": "ddddddddddd"}, {"video_id": B}) == "Two — Band (+1)", "the first one is gone"
    assert listed({"album_id": "MPREb_1"}) == "Greatest Hits"
    assert listed({"playlist_id": "PL1"}) == "Road Trip"
    for item in ({"spotify": f"https://open.spotify.com/playlist/{spotify_id}"}, {"playlist_id": f"spotify:playlist:{spotify_id}"},
                 {"album_id": f"spotify:album:{spotify_id}"}):
        assert listed(item) == "Today's Top Hits"
    assert listed({"album_id": "MPREb_1"}, label="Greatest Hits (Deluxe)") == "Greatest Hits (Deluxe)"
    assert listed({"video_id": A, "title": "One (Live)"}, {"video_id": B}) == "One (Live) (+1)"


@pytest.fixture
def windows(monkeypatch):
    """What library.py sees of Windows: it refuses a file whose whole path is over 259 characters, the temporary one too."""
    def within_limit(call):
        def run(source, target):
            if len(str(target)) > 259:
                raise FileNotFoundError(2, "The system cannot find the path specified", str(target))
            return call(source, target)
        return run

    monkeypatch.setattr(library, "os", SimpleNamespace(**{**vars(os), "name": "nt", "getpid": lambda: 12345,
                                                          "replace": within_limit(os.replace), "link": within_limit(os.link)}))
    monkeypatch.setattr(library, "threading", SimpleNamespace(get_ident=lambda: 12345))  # much longer on a Mac


def test_songs_with_long_names_are_saved_on_windows(songs, windows):
    concerto = "The Four Seasons, Violin Concerto in E Major, Op. 8 No. 1, RV 269, called the Spring, recorded in the Musikverein: "
    for i, movement in ((A, "I. Allegro"), (B, "II. Largo e pianissimo sempre")):
        songs[i] = Track(title=concerto + movement, artists=["Anne-Sophie Mutter", "Wiener Philharmoniker", "Herbert von Karajan"],
                         video_id=i, album="Vivaldi: The Four Seasons & Tartini: The Devil's Trill Sonata")
    deck = service.Deck("owner")
    job = get(deck, A, B, C)
    assert (job["done"], job["error"]) == (3, None)
    first, second, short = (deck.stream_source(i)[1] for i in (A, B, C))
    assert first != second and first.name.startswith("The Four Seasons") and first.parent.name.startswith("Vivaldi_ The Four")
    assert short == config.library() / "Band" / "Singles" / "Song c.m4a", "names that fit stay as they are"


def test_names_windows_keeps_for_devices_are_not_used_there(windows):
    root = Path("music")
    assert library.target_path(root, "AUX", "con.", None, "Nul") == root / "_AUX" / "_con" / "_Nul.m4a"
    assert library.target_path(root, "Auxiliary", "COM10", 1, "NUL") == root / "Auxiliary" / "COM10" / "01 NUL.m4a"

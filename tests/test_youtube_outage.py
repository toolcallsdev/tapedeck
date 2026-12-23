"""What people get when YouTube refuses a song, limits the server, or doesn't answer at all: the right words, and a
server that keeps answering everything else."""
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor, wait
from types import SimpleNamespace

import pytest
import requests
import yt_dlp
from starlette.testclient import TestClient

from tapedeck import (
    cli,
    config,
    genius,
    importer,
    server,
    service,
    stream,
    streams,
    ytm,
)
from tapedeck.library import Log
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER = "owner-token-0123456789"
H = {"Authorization": f"Bearer {OWNER}"}
SONG = "aaaaaaaaaaa"
AGE = "Sign in to confirm your age. This video may be inappropriate for some users."
BOT = "Sign in to confirm you\u2019re not a bot. This helps protect our community."


@pytest.fixture
def client(deck_env):
    service.default_runtime().streams.reset()
    with TestClient(create_app({"owner": OWNER, "agent": "a" * 20}, prewarm=False), raise_server_exceptions=False) as c:
        yield c
    service.default_runtime().streams.reset()


@pytest.fixture
def youtube_refuses(monkeypatch):
    """Call it with YouTube's reason: it then refuses every song. Returns the VPN-switch commands that were run."""
    switches = []
    monkeypatch.setattr(subprocess, "Popen", lambda argv, **kw: switches.append(argv) or SimpleNamespace(wait=lambda: 0))
    monkeypatch.setenv("TAPEDECK_ON_STREAM_BLOCKED", "switch-vpn now")
    monkeypatch.setattr(stream, "_visitor", lambda: "someone")

    def refuse(reason):
        def extract_info(self, url, download=True):
            raise yt_dlp.utils.DownloadError(f"ERROR: [youtube] {SONG}: {reason} Use --cookies for the authentication")
        answer = SimpleNamespace(json=lambda: {"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": reason}})
        monkeypatch.setattr(stream, "_session", lambda: SimpleNamespace(post=lambda *a, **kw: answer))
        monkeypatch.setattr(yt_dlp.YoutubeDL, "extract_info", extract_info)
        return switches
    return refuse


def test_an_age_restricted_song_is_not_youtube_blocking_the_server(client, youtube_refuses):
    switches = youtube_refuses(AGE)
    r = client.get(f"/api/stream/{SONG}", headers=H)
    assert (r.status_code, "age-restricted" in r.json()["error"]) == (404, True), r.text
    assert switches == [] and client.get("/api/status", headers=H).json()["youtube"]["youtube"] is None

    switches = youtube_refuses(BOT)  # this one is about the whole server
    r = client.get(f"/api/stream/{SONG}", headers=H)
    assert (r.status_code, r.json()["blocked"]) == (503, True)
    assert switches == [["switch-vpn", "now"]] and client.get("/api/status", headers=H).json()["youtube"]["youtube"] is False


def test_the_youtube_check_reports_a_bot_check(client, youtube_refuses, monkeypatch, capsys):
    switches = youtube_refuses(BOT)
    with pytest.raises(SystemExit) as stop:
        cli.cmd_check_stream(None)
    assert (stop.value.code, capsys.readouterr().out) == (1, "BLOCKED: YouTube bot check\n")
    assert switches == []  # the command only looks: the script that switches the VPN runs it

    monkeypatch.setitem(service._health, "switch_requested", time.time() - 16 * 60)  # a bot check may switch again by now
    r = client.post("/api/check-stream", headers=H)
    assert (r.status_code, r.json()) == (200, {"youtube": False, "detail": "YouTube bot check"})
    assert switches == [["switch-vpn", "now"]]


def _refused():
    raise requests.ConnectionError("Connection refused")


def _timed_out():
    raise requests.ReadTimeout("timed out")


def _answer(status, body=b"", **headers):
    return SimpleNamespace(status_code=status, headers=headers, iter_content=lambda size: iter([body]), close=lambda: None)


@pytest.mark.parametrize("old_host", [_refused, _timed_out, lambda: _answer(503), lambda: _answer(404)],
                         ids=["refused", "timeout", "503", "404"])
def test_a_song_whose_known_address_stopped_working_gets_a_new_one(client, monkeypatch, old_host):
    monkeypatch.setitem(service._streams, SONG, ("https://old.invalid/a", time.time() + 5 * 3600))
    monkeypatch.setattr(stream, "resolve", lambda video_id: "https://new.invalid/a")
    monkeypatch.setattr("tapedeck.server.requests.get", lambda url, **kw: old_host() if "old" in url else
                        _answer(206, b"music", **{"Content-Range": "bytes 0-4/5"}))
    r = client.get(f"/api/stream/{SONG}", headers=H)
    assert (r.status_code, r.content) == (200, b"music")


def test_a_song_no_address_works_for_is_tried_twice_and_then_said_to_fail(client, monkeypatch):
    tries = []
    monkeypatch.setattr(stream, "resolve", lambda video_id: "https://new.invalid/a")
    monkeypatch.setattr("tapedeck.server.requests.get", lambda url, **kw: tries.append(url) or _refused())
    r = client.get(f"/api/stream/{SONG}", headers=H)
    assert (r.status_code, "YouTube didn't answer" in r.json()["error"], len(tries)) == (502, True, 2)


def test_a_song_fails_within_a_minute_while_youtube_is_silent(client, monkeypatch):
    waited = []

    def request(self, method, url, timeout=None, **kw):
        waited.append(timeout)
        raise requests.ReadTimeout("timed out")

    def urlopen(self, req):  # the real yt-dlp, with every request of it running into its time limit
        waited.append(self.params.get("socket_timeout") or 20)  # 20: its default
        raise yt_dlp.networking.exceptions.TransportError("timed out")

    monkeypatch.setattr(requests.Session, "request", request)
    monkeypatch.setattr(yt_dlp.YoutubeDL, "urlopen", urlopen)
    monkeypatch.setitem(service._streams, SONG, ("https://old.invalid/a", time.time() + 5 * 3600))
    for known in (True, False):  # the first try forgets the address, and the apps try again by themselves
        waited.clear()
        r = client.get(f"/api/stream/{SONG}", headers=H)
        assert (r.status_code, service.default_runtime().streams.cached(SONG)) == (502, False), r.text
        assert len(waited) > 1 and sum(waited) <= 60, (known, waited)


@pytest.fixture
def lookups_hang(monkeypatch):
    """Dropped packets: every address YouTube's names have gets a time limit of its own, so one lookup takes minutes.
    Returns the songs looked up, and the event that lets the answers through."""
    asked, back = [], threading.Event()

    def look_up(video_id):
        asked.append(video_id)
        return "https://new.invalid/a" if back.wait(4) else _timed_out()

    monkeypatch.setattr(stream, "resolve", look_up)
    monkeypatch.setattr(streams, "LOOKUP_WAIT", 0.2, raising=False)
    yield asked, back
    back.set()


def test_a_song_whose_lookup_hangs_fails_in_time_and_plays_once_the_lookup_is_through(client, monkeypatch, lookups_hang):
    asked, back = lookups_hang
    monkeypatch.setattr("tapedeck.server.requests.get", lambda url, **kw: _refused() if "old" in url else
                        _answer(206, b"music", **{"Content-Range": "bytes 0-4/5"}))
    monkeypatch.setitem(service._streams, SONG, ("https://old.invalid/a", time.time() + 5 * 3600))
    began = time.monotonic()
    said = [client.get(f"/api/stream/{SONG}", headers=H).status_code for _ in range(3)]
    assert (said, time.monotonic() - began < 3) == ([502] * 3, True)
    back.set()
    for _ in range(500):
        if service.default_runtime().streams.cached(SONG):
            break
        time.sleep(0.01)
    assert client.get(f"/api/stream/{SONG}", headers=H).content == b"music"
    assert asked == [SONG], "every try after the first joins the lookup under way"


def test_a_new_proxy_does_not_wait_for_a_lookup_through_the_old_one(client, monkeypatch, lookups_hang):
    with pytest.raises(requests.Timeout):
        service.resolve_stream(SONG)
    service.default_runtime().reset_network()
    monkeypatch.setattr(stream, "resolve", lambda video_id: "https://new-exit.invalid/a")
    assert service.resolve_stream(SONG) == "https://new-exit.invalid/a"


def test_covers_that_wait_for_youtube_hold_up_nothing_else(client, tmp_path, monkeypatch):
    song = tmp_path / "lib" / "A" / "x.m4a"
    song.parent.mkdir(parents=True)
    song.write_bytes(b"music")
    log = Log()
    log.add(log.new_job(), SONG, None, song)
    log.close()
    back, asked = threading.Event(), []
    here = "/api/cover?u=https://i.ytimg.com/vi/here/hq.jpg"

    def fetch(u):
        if "/here/" in u:
            return _answer(200, b"\xff\xd8\xffjpeg", **{"content-type": "image/jpeg"})
        asked.append(u)
        back.wait(30)  # nothing comes back until the request gives up
        raise requests.ConnectTimeout("no answer")

    monkeypatch.setattr(server, "_fetch_cover", fetch)
    assert client.get(here, headers=H).status_code == 200
    with ThreadPoolExecutor(70) as pool:
        try:
            covers = [pool.submit(client.get, f"/api/cover?u=https://i.ytimg.com/vi/v{i}/hq.jpg", headers=H) for i in range(60)]
            seen = -1
            while seen != len(asked):  # until no more of them get through to YouTube
                seen = len(asked)
                time.sleep(0.3)
            others = {p: pool.submit(client.get, p, headers=H) for p in ("/api/health", "/api/library", f"/api/stream/{SONG}", here)}
            wait(others.values(), timeout=10)
            assert [p for p, f in others.items() if not f.done()] == []
        finally:
            back.set()
    assert {f.result().status_code for f in others.values()} == {200} and {f.result().status_code for f in covers} == {502}


@pytest.mark.parametrize("artists", [1, 5])
def test_profile_and_wrapped_do_not_wait_for_artist_pictures_that_do_not_come(client, deck_env, monkeypatch, artists):
    covers = [f"https://lh3.googleusercontent.com/{n}" for n in range(artists)]
    for n, cover in enumerate(covers):
        Store().add_event({"video_id": f"song{n:07d}", "title": f"Song {n}", "artists": [f"Artist {n}"],
                           "artist_id": f"UCartist{n}", "cover": cover}, "play")
    back = threading.Event()

    def artist(channel_id):
        back.wait(10)  # a third of the client's own time limit
        raise requests.ConnectTimeout("no answer")

    monkeypatch.setattr(deck_env, "artist", artist)
    monkeypatch.setattr(service, "PORTRAIT_WAIT", 0.3)
    try:
        began = time.monotonic()
        profile, wrapped = (client.get(p, headers=H).json()["top_artists"] for p in ("/api/profile", "/api/recap?period=week"))
        took = time.monotonic() - began
    finally:
        back.set()
    assert took < 8
    assert (sorted(a["cover"] for a in profile), len(wrapped)) == (covers, artists), "Profile shows the covers it has meanwhile"


def test_a_home_built_while_youtube_music_is_down_does_not_ask_about_every_song_ever_played(deck_env):
    store, songs, asked = Store(), [f"song{n:07d}" for n in range(60)], []
    for n, song in enumerate(songs):  # the newest first
        store.add_event({"video_id": song, "title": f"Song {n}", "artists": [f"Artist {n % 20}"], "album": "Album"},
                        "finish", time.time() - 3600 * n)

    def down(video_id, limit=25):
        asked.append(video_id)
        _refused()

    radio, deck_env.radio = deck_env.radio, down
    genius.build(store, deck_env, set())
    assert len(asked) <= genius.SEEDS + 3

    asked.clear()  # a song that has no radio is an answer: the ones before it still get their row
    deck_env.radio = lambda video_id, limit=25: asked.append(video_id) or (radio(video_id) if video_id in songs[30:32] else [])
    genius.build(store, deck_env, set())
    assert asked[-2:] == songs[30:32]


class Down:
    """YouTube Music's clients when nothing gets through: whatever is asked fails at once."""

    def __getattr__(self, name):
        return lambda *args, **kw: _refused()


@pytest.mark.parametrize("again", ["", "?refresh=1"], ids=["opened-again", "refreshed"])
def test_a_home_first_built_during_an_outage_fills_in_once_youtube_music_answers(client, deck_env, monkeypatch, again):
    def rows(path="/api/feed"):
        shelves = client.get(path, headers=H).json()["shelves"]
        for _ in range(500):  # until what this started in the background is done
            if not service._refreshing and service.default_runtime().feeds.wait_for_builds():
                break
            time.sleep(0.01)
        return {s["source"] for s in shelves}

    Store().add_event({"video_id": SONG, "title": "Old favourite", "artists": ["Someone"], "album": "LP"}, "finish",
                      time.time() - 10 * 86400)
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    with monkeypatch.context() as outage:
        outage.setattr(service, "_ytm", Down())
        outage.setattr(service, "_visitor", Down())
        assert rows() == {"history"}
    if not again:
        assert rows() == {"history"}, "what there is shows at once, and a new one is built behind it"
    assert "genius" in rows("/api/feed" + again)


@pytest.fixture
def youtube_music_answers(monkeypatch):
    """Call it with a status and a body: the real YouTube Music client then gets that for every request."""
    def answer_with(status, reason, body):
        def send(self, request, **kw):
            r = requests.Response()
            r.status_code, r.reason, r.url, r._content = status, reason, request.url, body.encode()
            return r
        real = ytm.YTM(gap=0)
        real._api = ytm._ytmusic()
        ytm._set_visitor_id(real._api, "someone")
        monkeypatch.setattr(requests.Session, "send", send)
        monkeypatch.setattr(service, "_ytm", real)
        monkeypatch.setattr(cli, "_make_ytm", lambda: real)
    return answer_with


@pytest.mark.parametrize("answer", [(429, "Too Many Requests", "<html>Our systems have detected unusual traffic</html>"),
                                    (403, "Forbidden", "<!DOCTYPE html><title>Error 403</title>"),
                                    (403, "Forbidden", "\n <html>"), (403, "Forbidden", ""),
                                    (503, "Service Unavailable", '{"error": {"message": "Try again later."}}')],
                         ids=["rate-limit-page", "refusal-page", "page-after-a-blank-line", "empty-refusal", "server-error"])
def test_youtube_music_refusing_the_server_reads_as_no_answer(client, youtube_music_answers, monkeypatch, tmp_path, answer):
    youtube_music_answers(*answer)
    paths = ("/api/search?q=hello", "/api/search?q=hello&kind=all", "/api/album/MPREb_one", "/api/artist/UCone",
             "/api/playlist/PLone", f"/api/radio/{SONG}", f"/api/autoplay/{SONG}", f"/api/track/{SONG}")
    said = {p: (r.status_code, r.text) for p in paths for r in [client.get(p, headers=H)]}
    assert said == dict.fromkeys(paths, (502, '{"error":"YouTube didn\'t answer. Try again in a moment."}'))
    monkeypatch.setattr(config, "env_path", lambda: tmp_path / "env")
    with pytest.raises(SystemExit, match=str(answer[0])):
        cli.main(["search", "hello"])


@pytest.mark.parametrize("path", ["/api/album/MPREb_one", "/api/playlist/PLone"])
def test_what_youtube_music_no_longer_has_is_not_found(client, youtube_music_answers, path):
    youtube_music_answers(404, "Not Found", '{"error": {"message": "Requested entity was not found."}}')
    r = client.get(path, headers=H)
    assert (r.status_code, r.json()) == (404, {"error": "YouTube Music doesn't have this anymore."})


def test_a_private_playlist_says_how_to_share_it_wherever_its_link_goes(client, youtube_music_answers):
    youtube_music_answers(200, "OK", '{"responseContext": {}}')  # a private or missing list: a page without contents, and no error
    page = client.get("/api/playlist/PLone", headers=H)
    brought_over = client.post("/api/my/playlists/import", headers=H, json={"link": "https://music.youtube.com/playlist?list=PLone"})
    assert (page.status_code, page.json()) == (brought_over.status_code, brought_over.json()) == (400, {"error": importer.YT_NOT_SHARED})
    with pytest.raises(ValueError, match="private or it doesn't exist"):  # what its download says in Activity
        service.expand([{"playlist_id": "PLone"}], service._ytm)

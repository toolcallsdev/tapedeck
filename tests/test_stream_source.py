"""Where a song's audio comes from: the library when its file is there, else YouTube, and one of the two for as long as it plays."""
import os
import re
import threading
import time
from concurrent.futures import ThreadPoolExecutor, wait

import pytest
import requests
from starlette.testclient import TestClient

from tapedeck import server, service, streams
from tapedeck.library import Log
from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "o" * 20, "a" * 20
VID = "aaaaaaaaaaa"
STREAMED = bytes(i % 251 for i in range(300_000))
SAVED = b"other layout, tags and a cover" + bytes(i % 241 for i in range(280_000))


class Upstream:
    """googlevideo's answer: the asked range of STREAMED as a 206, or a refusal."""

    def __init__(self, headers, status):
        m = re.match(r"bytes=(\d+)-(\d*)", headers["Range"])
        start, end = int(m[1]), min(int(m[2] or len(STREAMED) - 1), len(STREAMED) - 1)
        self.status_code, self.body = status, STREAMED[start:end + 1]
        self.headers = {"Content-Range": f"bytes {start}-{end}/{len(STREAMED)}", "Content-Length": str(len(self.body))}

    def iter_content(self, size):
        yield self.body

    def close(self):
        pass


@pytest.fixture
def youtube(monkeypatch):
    """What YouTube answers with; a test can change it."""
    says = {"status": 206}
    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: "https://upstream.invalid/a")
    monkeypatch.setattr(server, "_http_get", lambda url, headers=None, **kw: Upstream(headers, says["status"]))
    service.default_runtime().streams.reset()
    monkeypatch.setitem(service._streams, VID, ("https://upstream.invalid/a", time.time() + 3600))  # as after a lookup
    return says


@pytest.fixture
def client(deck_env, youtube):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False), raise_server_exceptions=False) as c:
        yield c


def part(client, asked, token=OWNER):
    r = client.get(f"/api/stream/{VID}?t={token}", headers={"Range": asked})
    return r.status_code, r.headers.get("content-range"), r.content


def save(tmp_path):
    """What the download job does when the song has landed."""
    path = tmp_path / "lib" / "Someone" / "Singles" / "Song.m4a"
    path.parent.mkdir(parents=True)
    path.write_bytes(SAVED)
    log = Log()
    log.add(log.new_job(label="Song"), VID, None, path, {"title": "Song", "artist": "Someone", "album": "Singles"})
    return path


def test_a_download_that_lands_mid_song_does_not_change_the_playing_file(client, tmp_path):
    """The player has read the index of YouTube's file: bytes of the library's file at the same address are noise to it."""
    assert part(client, "bytes=0-")[2] == STREAMED
    save(tmp_path)
    seek = (206, f"bytes 200000-200999/{len(STREAMED)}", STREAMED[200_000:201_000])
    assert part(client, "bytes=200000-200999") == seek
    assert part(client, "bytes=0-1")[1] == f"bytes 0-1/{len(STREAMED)}", "a second look at the start is still the same play"
    assert part(client, "bytes=200000-200999") == seek
    other = Store().add_account("sara")  # a player that starts the song now has the file
    assert part(client, "bytes=0-", other) == (206, f"bytes 0-{len(SAVED) - 1}/{len(SAVED)}", SAVED)


def test_a_song_begun_from_youtube_plays_from_the_library_when_youtube_refuses(client, tmp_path, youtube):
    part(client, "bytes=0-")
    save(tmp_path)
    youtube["status"] = 403
    assert part(client, "bytes=200000-200999")[0] == 502, "never bytes of another file in the middle of a song"
    assert part(client, "bytes=0-") == (206, f"bytes 0-{len(SAVED) - 1}/{len(SAVED)}", SAVED)
    assert part(client, "bytes=1000-1999") == (206, f"bytes 1000-1999/{len(SAVED)}", SAVED[1000:2000])


@pytest.mark.parametrize("known", [True, False], ids=["its address still good", "its address run out"])
def test_a_saved_song_starts_soon_while_youtube_gives_no_answer(client, tmp_path, monkeypatch, known):
    """Also on a player that had it from YouTube before the download. Nothing sleeps: each step says how long it would take."""
    waited = []

    def silent(seconds):
        waited.append(seconds)
        raise requests.ConnectTimeout("packets are dropped")
    part(client, "bytes=0-")
    save(tmp_path)
    if not known:
        monkeypatch.delitem(service._streams, VID)
    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: service._streams[VID][0] if known and not fresh
                        else silent(streams.LOOKUP_WAIT))
    monkeypatch.setattr(server, "_http_get", lambda url, timeout, **kw: silent(timeout[0] if isinstance(timeout, tuple) else timeout))
    assert part(client, "bytes=0-")[2] == SAVED
    assert sum(waited) <= 5, waited
    assert part(client, "bytes=1000-1999")[2] == SAVED[1000:2000]


@pytest.mark.skipif(not hasattr(os, "geteuid") or os.geteuid() == 0, reason="root reads everything")
@pytest.mark.parametrize("locked", ["song", "folder"])
def test_a_song_whose_file_cannot_be_read_streams_from_youtube(client, tmp_path, locked):
    song = save(tmp_path)
    shut = song if locked == "song" else song.parent
    shut.chmod(0)
    try:
        r = client.get(f"/api/stream/{VID}?t={OWNER}")
    finally:
        shut.chmod(0o755)
    assert str(tmp_path) not in r.text, "the server's folder is nobody's business"
    assert (r.status_code, r.content) == (200, STREAMED)


@pytest.fixture
def hang(monkeypatch):
    """hang(path): from now on nobody who looks at what is under it gets an answer, as on a hard NFS mount whose server is
    gone. Returns the looks that wait, and the event that ends it; a server that waits for the drive gets it back after 15 s."""
    back, waiting = threading.Event(), []
    late = threading.Timer(15, back.set)

    def start(path):
        def stuck(look):
            def answer(p, *args, **kwargs):
                if isinstance(p, (str, os.PathLike)) and os.fspath(p).startswith(str(path)) and not back.is_set():
                    waiting.append(p)
                    back.wait()
                return look(p, *args, **kwargs)
            return answer
        monkeypatch.setattr(os, "stat", stuck(os.stat))
        monkeypatch.setattr(os, "lstat", stuck(os.lstat))
        late.start()
        return waiting, back
    yield start
    late.cancel()
    back.set()


def test_a_song_plays_from_youtube_while_the_drive_with_its_file_hangs(client, tmp_path, hang):
    song, sara = save(tmp_path), Store().add_account("sara")
    assert part(client, "bytes=0-", sara)[2] == SAVED
    _, back = hang(tmp_path / "lib")
    assert part(client, "bytes=0-")[2] == STREAMED
    assert part(client, "bytes=1000-1999")[2] == STREAMED[1000:2000]
    assert part(client, "bytes=1000-1999", sara)[0] == 502, "never bytes of another file in the middle of a song"
    assert part(client, "bytes=0-", sara)[2] == STREAMED, "but it can start over"
    assert not back.is_set(), "it answered only when the drive did"
    back.set()
    assert song.exists() and part(client, "bytes=0-", Store().add_account("omar"))[2] == SAVED


def test_songs_that_wait_for_a_drive_hold_up_nothing_else(client, tmp_path, hang):
    waiting, back = hang(save(tmp_path))  # the folder still answers, from what the computer remembers of it
    with ThreadPoolExecutor(60) as pool:
        plays = [pool.submit(part, client, "bytes=0-") for _ in range(45)]
        seen = -1
        while seen != len(waiting):  # until no more of them get through to the drive
            seen = len(waiting)
            time.sleep(0.3)
        others = {p: pool.submit(client.get, p, headers={"Authorization": f"Bearer {OWNER}"}) for p in ("/api/health", "/api/library", "/")}
        wait(others.values(), timeout=5)
        late = [p for p, f in others.items() if not f.done()]
        back.set()
    assert (late, {f.result().status_code for f in others.values()}, {f.result()[2] for f in plays}) == ([], {200}, {SAVED})

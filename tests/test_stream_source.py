"""Where a song's audio comes from: the library when its file is there, else YouTube, and one of the two for as long as it plays."""
import os
import re

import pytest
from starlette.testclient import TestClient

from tapedeck import server, service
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

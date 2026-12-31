"""A song in pieces (hls.py): the same sound as the file it is cut from, and only what is asked for is read."""
import re
import threading
import time
from pathlib import Path

import pytest
import requests
from starlette.testclient import TestClient

from tapedeck import hls, server, service
from tapedeck.library import Log
from tapedeck.server import create_app

OWNER, AGENT = "o" * 20, "a" * 20
VID = "aaaaaaaaaaa"
DATA = Path(__file__).parent / "data"
BLOCKS = (DATA / "tone-blocks.m4a").read_bytes()  # ten seconds to a block with an index in front, as YouTube has it
PLAIN = DATA / "tone.m4a"                         # an ordinary m4a, as a download is once ffmpeg has been over it


def frames(piece: bytes) -> tuple[list[bytes], int, int]:
    """(each AAC frame, first tick, ticks in all) of one piece."""
    samples, at, i = hls._block_samples(piece)
    out = []
    for size, _ in samples:
        out.append(piece[i:i + size])
        i += size
    assert i == len(piece), "the table and the sound have different lengths"
    return out, at, sum(ticks for _, ticks in samples)


def sound_of(song: hls.Song) -> list[bytes]:
    out, clock = [], 0
    for n in range(len(song.lengths)):
        got, at, ticks = frames(song.piece(n))
        assert at == clock, f"piece {n} starts at another time than the one before it ends"
        clock += ticks
        out += got
    return out


def blocks_frames() -> list[bytes]:
    out, moof = [], b""
    for kind, start, _, end in hls._boxes(BLOCKS):
        if kind == b"moof":
            moof = BLOCKS[start:end]
        elif kind == b"mdat":
            out += frames(moof + BLOCKS[start:end])[0]
    return out


def test_pieces_hold_every_frame_of_youtubes_file():
    song = hls.from_youtube(lambda a, b: BLOCKS[a:b])
    assert sound_of(song) == blocks_frames()
    assert sum(song.lengths) == pytest.approx(25, abs=0.1)
    assert max(song.lengths) < 2.1
    assert max(song.lengths[:2]) < 1.1


@pytest.mark.parametrize("name", ["tone.m4a", "tone-blocks.m4a"])
def test_pieces_hold_every_frame_of_a_download(name):
    song = hls.from_file(DATA / name)
    assert sound_of(song) == blocks_frames()
    assert sum(song.lengths) == pytest.approx(25, abs=0.1)


def test_the_first_piece_needs_only_the_first_block():
    asked = []
    song = hls.from_youtube(lambda a, b: asked.append((a, b)) or BLOCKS[a:b])
    song.piece(0)
    second = [start for kind, start, _, _ in hls._boxes(BLOCKS) if kind == b"moof"][1]
    assert max(end for start, end in asked if start) == second


def test_tags_and_cover_stay_out_of_the_header(tmp_path):
    from mutagen.mp4 import MP4, MP4Cover
    path = tmp_path / "song.m4a"
    path.write_bytes(PLAIN.read_bytes())
    m = MP4(path)
    m["covr"] = [MP4Cover(b"\xff\xd8" + bytes(200_000), MP4Cover.FORMAT_JPEG)]
    m.save()
    song = hls.from_file(path)
    assert len(song.init) < 1500
    assert sound_of(song) == blocks_frames()


@pytest.mark.parametrize("data", [b"", b"not a song at all", BLOCKS[:400], PLAIN.read_bytes()[:5000]])
def test_a_file_that_cant_be_cut_up_says_so(data, tmp_path):
    (tmp_path / "x.m4a").write_bytes(data)
    with pytest.raises(hls.Unsplittable):
        hls.from_file(tmp_path / "x.m4a")
    with pytest.raises(hls.Unsplittable):
        hls.from_youtube(lambda a, b: data[a:b])


def test_damaged_tables_are_neither_followed_nor_believed(tmp_path):
    """Found by fuzzing: a frame of 2 GB was read into memory, and a table that ends too soon raised struct.error."""
    plain = PLAIN.read_bytes()
    at = plain.index(b"stsz") + 12  # the first frame's size; before it the count
    path = tmp_path / "x.m4a"
    for damage in ((at + 4, b"\x7f\xff\xff\xff"), (at, b"\xff\xff\xff\xff"), (at, b"\x00\x10\x00\x00")):
        path.write_bytes(plain[:damage[0]] + damage[1] + plain[damage[0] + 4:])
        with pytest.raises(hls.Unsplittable):
            hls.from_file(path)
    index = BLOCKS.index(b"sidx") + 28
    cut = BLOCKS[:index - 2] + b"\xff\xff" + BLOCKS[index:]  # more blocks in the index than there are
    with pytest.raises(hls.Unsplittable):
        hls.from_youtube(lambda a, b: cut[:600][a:b] if a == 0 else cut[a:b])


def test_frames_that_share_their_bytes_are_not_read_over_and_over(tmp_path):
    """Every frame is inside the file, but all of them at the same place: a small file whose one piece would be gigabytes."""
    plain = PLAIN.read_bytes()

    def put(d, at, *numbers):
        return d[:at] + b"".join(n.to_bytes(4, "big") for n in numbers) + d[at + 4 * len(numbers):]
    count, sizes, runs, chunks = 200, *(plain.index(name) for name in (b"stsz", b"stsc", b"stco"))
    bad = put(plain, sizes + 8, len(plain) // 2, count)  # one size for all frames
    bad = put(bad, runs + 8, 1, 1, 1)                    # each frame a chunk of its own
    room = int.from_bytes(plain[chunks - 4:chunks], "big") + 4 * count  # the table of chunks grows, and the boxes around it
    table = put(bytes(8 + 4 * count + 8), 0, room).replace(bytes(4), b"stco", 1)
    table = put(table, 12, count)
    at, moov = chunks - 4, plain.index(b"moov") - 4
    grown = len(table) - int.from_bytes(plain[at:at + 4], "big")
    bad = put(bad[:at] + put(table, 0, len(table)) + bad[at + int.from_bytes(plain[at:at + 4], "big"):], at, len(table))
    for name in (b"moov", b"trak", b"mdia", b"minf", b"stbl"):
        i = bad.index(name, moov) - 4
        bad = put(bad, i, int.from_bytes(bad[i:i + 4], "big") + grown)
    path = tmp_path / "x.m4a"
    path.write_bytes(bad)
    with pytest.raises(hls.Unsplittable, match="past its end"):
        hls.from_file(path)


def test_a_block_that_ends_too_soon_is_not_served():
    cut = bytearray(BLOCKS[:-500])
    cut[cut.rindex(b"mdat") - 4:cut.rindex(b"mdat")] = bytes(4)  # "to the end of the file"
    song = hls.from_youtube(lambda a, b: bytes(cut[a:b]))
    with pytest.raises(hls.Unsplittable):
        song.piece(len(song.lengths) - 1)


def test_an_index_that_points_far_away_is_not_followed():
    """Each size in the index becomes a request to YouTube, read into memory."""
    at = BLOCKS.index(b"sidx") + 28  # the first block's size
    asked = []

    def read(a, b):
        asked.append(b - a)
        return (BLOCKS[:at] + b"\x7f\xff\xff\xff" + BLOCKS[at + 4:])[a:b]
    with pytest.raises(hls.Unsplittable):
        hls.from_youtube(read)
    assert max(asked) <= hls.BLOCK_MAX


def test_those_who_wait_for_a_read_that_fails_fail_with_it():
    shelf, reads, errors = hls.Shelf(2), [], []

    def read():
        reads.append(1)
        time.sleep(0.05)
        raise OSError("down")

    def ask():
        try:
            shelf.get("k", read)
        except OSError as e:
            errors.append(str(e))
    threads = [threading.Thread(target=ask) for _ in range(5)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert (len(reads), errors) == (1, ["down"] * 5)


def test_two_who_want_the_same_wait_for_one_read():
    shelf, reads = hls.Shelf(2), []

    def read():
        reads.append(1)
        time.sleep(0.05)
        return "x"
    threads = [threading.Thread(target=shelf.get, args=("k", read)) for _ in range(5)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert len(reads) == 1
    with pytest.raises(OSError):
        shelf.get("bad", lambda: (_ for _ in ()).throw(OSError()))
    assert shelf.get("bad", lambda: "now") == "now"


class Upstream:
    def __init__(self, headers, status, file, packed):
        a, b = map(int, re.match(r"bytes=(\d+)-(\d+)", headers["Range"]).groups())
        self.status_code, self.content, self.headers = status, file[a:b + 1] if status == 206 else b"", {"Content-Encoding": "gzip"} if packed else {}

    def close(self):
        pass


@pytest.fixture
def youtube(monkeypatch):
    says = {"status": [], "fresh": [], "reads": 0, "file": BLOCKS, "packed": False, "streamed": True}

    def get(url, headers=None, **kw):
        says["reads"] += 1
        says["streamed"] &= kw.get("stream", False)
        return Upstream(headers, says["status"].pop(0) if says["status"] else 206, says["file"], says["packed"])

    def resolve(vid, fresh=False):
        says["fresh"].append(fresh)
        return "https://upstream.invalid/a"
    monkeypatch.setattr(service, "resolve_stream", resolve)
    monkeypatch.setattr(server, "_http_get", get)
    monkeypatch.setattr(server, "_hls_songs", hls.Shelf(9))
    monkeypatch.setattr(server, "_hls_blocks", hls.Shelf(9))
    return says


@pytest.fixture
def client(deck_env, youtube):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False), raise_server_exceptions=False) as c:
        yield c


def addresses(playlist: str) -> list[str]:
    found = re.findall(r'URI="([^"]+)"', playlist) + [line for line in playlist.splitlines() if line and line[0] != "#"]
    return [f"/api/hls/{VID}/{a}" for a in found]


def test_a_player_can_follow_the_playlist(client):
    r = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}")
    assert (r.status_code, r.headers["content-type"]) == (200, "application/vnd.apple.mpegurl")
    init, *pieces = addresses(r.text)
    assert client.get(init).content.startswith(b"\x00\x00\x00")
    got = []
    for a in pieces:
        p = client.get(a)
        assert (p.status_code, p.headers.get("content-encoding")) == (200, None)
        got += frames(p.content)[0]
    assert got == blocks_frames()


def test_no_token_no_song(client):
    for part in ("index.m3u8", "y/init.mp4", "y/0.m4s", "f/0.m4s"):
        assert client.get(f"/api/hls/{VID}/{part}").status_code == 401


def test_what_isnt_there(client):
    for part in ("y/99.m4s", "y/-1.m4s", "y/x", "z/0.m4s", "f/0.m4s", "y/../../etc"):
        assert client.get(f"/api/hls/{VID}/{part}?t={OWNER}").status_code == 404, part
    assert client.get(f"/api/hls/nope/index.m3u8?t={OWNER}").status_code == 400
    assert client.get(f"/api/hls/nope/y/0.m4s?t={OWNER}").status_code == 400


def test_a_refused_address_is_looked_up_once_more(client, youtube):
    youtube["status"] = [403]
    assert client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}").status_code == 200
    assert youtube["fresh"].count(True) == 1


def test_a_line_that_breaks_in_the_middle_is_tried_once_more(client, youtube, monkeypatch):
    class Broken(Upstream):
        @property
        def content(self):
            raise requests.exceptions.ChunkedEncodingError("broke off")

        @content.setter
        def content(self, _):
            pass
    good, calls = server._http_get, []

    def get(url, headers=None, **kw):
        calls.append(1)
        return Broken(headers, 206, BLOCKS, False) if len(calls) == 1 else good(url, headers=headers, **kw)
    monkeypatch.setattr(server, "_http_get", get)
    assert client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}").status_code == 200
    assert youtube["fresh"].count(True) == 1


def test_a_compressed_refusal_is_a_refusal_too(client, youtube):
    youtube["status"], youtube["packed"] = [403, 403], True
    assert client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}").status_code == 502
    assert youtube["fresh"].count(True) == 1
    r = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}", follow_redirects=False)
    assert r.status_code == 307, "compressed sound can't be cut up"
    assert youtube["streamed"], "an answer with the whole song must not be read before its status is known"


def test_a_song_youtube_refuses(client, youtube):
    youtube["status"] = [403, 403]
    r = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}")
    assert r.status_code == 502
    assert "refused" in r.json()["error"]
    assert client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}").status_code == 200, "a refusal must not stick"


def test_a_layout_that_cant_be_cut_up_plays_whole(client, monkeypatch):
    monkeypatch.setattr(hls, "from_youtube", lambda read: (_ for _ in ()).throw(hls.Unsplittable("odd")))
    r = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}", follow_redirects=False)
    assert (r.status_code, r.headers["location"]) == (307, f"/api/stream/{VID}?t={OWNER}")


def test_another_file_of_the_song_is_not_cut_up_as_the_old_one(client, youtube):
    last = addresses(client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}").text)[-1]
    youtube["file"] = bytes(64) + BLOCKS
    assert client.get(last).status_code == 502
    r = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}", follow_redirects=False)
    assert r.status_code == 307, "the old file's header was still used"
    youtube["file"] = BLOCKS
    assert client.get(last).status_code == 200


def test_a_shorter_file_is_not_a_refusal(client, youtube, monkeypatch):
    said = []
    monkeypatch.setattr(service, "note_stream", lambda *a: said.append(a))
    youtube["status"] = [416]
    assert client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}", follow_redirects=False).status_code == 307
    assert (False,) not in [a[:1] for a in said]


def test_a_download_that_has_just_gone_plays_from_youtube(client, youtube, tmp_path, monkeypatch):
    monkeypatch.setattr(Log, "have", lambda self, vid: tmp_path / "gone.m4a")
    assert client.get(f"/api/hls/{VID}/f/0.m4s?t={OWNER}").status_code == 404
    assert youtube["fresh"] == [], "YouTube isn't asked about a library file"
    assert "y/0.m4s" in client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}").text


def test_a_download_plays_from_the_library_and_only_the_owner_learns_of_it(client, youtube, tmp_path):
    path = tmp_path / "lib" / "Someone" / "Singles" / "Song.m4a"
    path.parent.mkdir(parents=True)
    path.write_bytes(PLAIN.read_bytes())
    log = Log()
    log.add(log.new_job(label="Song"), VID, None, path, {"title": "Song", "artist": "Someone", "album": "Singles"})
    mine = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}").text
    assert "f/0.m4s" in mine
    assert youtube["reads"] == 0
    got = [f for a in addresses(mine)[1:] for f in frames(client.get(a).content)[0]]
    assert got == blocks_frames()
    assert "y/0.m4s" in client.get(f"/api/hls/{VID}/index.m3u8?t={AGENT}").text
    assert client.get(f"/api/hls/{VID}/f/0.m4s?t={AGENT}").status_code == 404
    assert client.get(f"/api/hls/{VID}/y/0.m4s?t={OWNER}").status_code == 200, "a song goes on from where its playlist said"


def test_the_playlist_is_small_on_the_wire(client):
    r = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}", headers={"Accept-Encoding": "gzip"})
    assert r.headers["content-encoding"] == "gzip"
    assert int(r.headers["content-length"]) < 400


def _primed_blocks(priming: int = 1600, only_first: bool = False) -> bytes:
    """Copy of BLOCKS with `priming` ticks subtracted from sidx[0]'s subsegment_duration (as YouTube Music's elst does)."""
    si, _ = hls._find(BLOCKS, "sidx")
    wide = BLOCKS[si] > 0
    count_at = si + (28 if wide else 20) + 2
    first_ticks_at = count_at + 2 + 4
    ticks = hls._u32(BLOCKS, first_ticks_at)
    out = bytearray(BLOCKS)
    out[first_ticks_at:first_ticks_at + 4] = (ticks - priming).to_bytes(4, "big")
    if only_first:
        out[count_at:count_at + 2] = (1).to_bytes(2, "big")
    return bytes(out)


def test_priming_delay_in_first_block_index_still_plays(client, youtube):
    """YouTube Music AAC tracks have an elst priming delay (typically 1600 ticks) subtracted from sidx[0],
    so ceil(sidx[0]/1024) is one frame short of block 0's real sample count."""
    primed = _primed_blocks(1600)
    song = hls.from_youtube(lambda a, b: primed[a:b])
    assert sound_of(song) == blocks_frames()
    youtube["file"] = primed
    r = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}")
    assert r.status_code == 200
    got = []
    for a in addresses(r.text)[1:]:
        p = client.get(a)
        assert p.status_code == 200, a
        got += frames(p.content)[0]
    assert got == blocks_frames()


def test_one_block_primed_song_keeps_all_frames():
    primed = _primed_blocks(1600, only_first=True)
    song = hls.from_youtube(lambda a, b: primed[a:b])
    moofs = [start for kind, start, _, _ in hls._boxes(BLOCKS) if kind == b"moof"]
    first_only = frames(BLOCKS[moofs[0]:moofs[1]])[0]
    assert sound_of(song) == first_only


def test_truncated_first_block_redirects_on_playlist_instead_of_502(client, youtube):
    moofs = [start for kind, start, _, _ in hls._boxes(BLOCKS) if kind == b"moof"]
    cut = bytearray(BLOCKS[:moofs[1] - 500])
    mdat = cut.index(b"mdat", moofs[0])
    cut[mdat - 4:mdat] = bytes(4)
    youtube["file"] = bytes(cut)
    r = client.get(f"/api/hls/{VID}/index.m3u8?t={OWNER}", follow_redirects=False)
    assert (r.status_code, r.headers.get("location")) == (307, f"/api/stream/{VID}?t={OWNER}")

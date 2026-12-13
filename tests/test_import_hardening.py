"""Hardening & regression seam tests for exports, bulk import, playlist link importer, Spotify, and Apple Music."""
import io
import json
import plistlib
import sqlite3
import threading
import time
import zipfile

import pytest
import requests

from tapedeck import apple, bulk, exports, http_pool, importer, service, spotify
from tapedeck.models import Track, Unreachable
from tapedeck.store import Store


def _zip_bytes(files: dict[str, bytes], compress: int = zipfile.ZIP_DEFLATED) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compress) as z:
        for k, v in files.items():
            z.writestr(k, v)
    return buf.getvalue()


def _zstd_method_zip(entry_name: str, payload: bytes) -> bytes:
    """Build a zip whose entry declares compression method 93 (zstd), which stdlib zipfile rejects with NotImplementedError."""
    raw = bytearray(_zip_bytes({entry_name: payload}))
    raw[8:10] = (93).to_bytes(2, "little")
    cd = raw.index(b"PK\x01\x02")
    raw[cd + 10:cd + 12] = (93).to_bytes(2, "little")
    return bytes(raw)


# ---- Slice 1: exports.py -----------------------------------------------------------------------------------------
def test_apple_xml_does_not_swallow_max_total_budget(monkeypatch):
    monkeypatch.setattr(exports, "MAX_FILE", 10_000)
    monkeypatch.setattr(exports, "MAX_TOTAL", 15_000)
    files = {f"f{i}.xml": b"<plist>Major Version" + b" " * 9_000 for i in range(10)}
    exp = exports.Export.from_files(files)
    with pytest.raises(ValueError, match="too large"):
        exports.read(exp)
    assert exp.total <= 25_000, f"budget bypass: read {exp.total} bytes past MAX_TOTAL"


def test_apple_xml_does_not_swallow_max_file_limit(monkeypatch):
    monkeypatch.setattr(exports, "MAX_FILE", 5_000)
    monkeypatch.setattr(exports, "MAX_TOTAL", 50_000)
    exp = exports.Export.from_files({"big.xml": b"<plist>Major Version" + b" " * 4_900})
    # Override opener to simulate a zip entry whose decompressed size exceeds MAX_FILE
    exp.files["big.xml"] = lambda: io.BytesIO(b"<plist>Major Version" + b" " * 6_000)
    with pytest.raises(ValueError, match="too large"):
        exports.read(exp)


def test_nested_zstd_zip_normalizes_to_valueerror_instead_of_500(tmp_path):
    inner = _zip_bytes({"Apple Music Library Tracks.json": b"[]"})
    outer = _zstd_method_zip("Apple_Media_Services.zip", inner)
    p = tmp_path / "outer.zip"
    p.write_bytes(outer)
    with exports.Export.from_path(p) as exp, pytest.raises(ValueError):
        exports.read(exp)


def test_nested_corrupt_zip_beside_valid_library_still_reads(tmp_path):
    inner = _zip_bytes({"ignored.json": b"{}"})
    outer_bad = _zstd_method_zip("broken.zip", inner)
    # Build a single zip containing both valid Spotify files and a corrupt/zstd sibling zip
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("Spotify Account Data/YourLibrary.json", b'{"artists": [{"name": "Fleetwood Mac"}]}')
        z.writestr("other.zip", b"not actually a zip at all")
    p = tmp_path / "mixed.zip"
    p.write_bytes(buf.getvalue())
    with exports.Export.from_path(p) as exp:
        lib = exports.read(exp)
    assert lib.service == "spotify" and lib.artists == [{"name": "Fleetwood Mac"}]
    # Also verify Export.from_files handles zstd/corrupt inner zip without crashing
    with exports.Export.from_files(
        {"Spotify Account Data/YourLibrary.json": b'{"artists": [{"name": "Daft Punk"}]}'},
        {"broken.zip": outer_bad},
    ) as exp2:
        lib2 = exports.read(exp2)
    assert lib2.service == "spotify" and lib2.artists == [{"name": "Daft Punk"}]


def test_folder_mode_skips_corrupt_zip_and_enforces_nested_and_entry_limits(tmp_path, monkeypatch):
    # Corrupt sibling zip in a valid folder does not crash with BadZipFile
    d = tmp_path / "valid_folder"
    (d / "Spotify Account Data").mkdir(parents=True)
    (d / "Spotify Account Data" / "YourLibrary.json").write_bytes(b'{"artists": [{"name": "Van Halen"}]}')
    (d / "broken.zip").write_bytes(b"corrupt zip bytes")
    with exports.Export.from_path(d) as exp:
        lib = exports.read(exp)
    assert lib.service == "spotify" and lib.artists == [{"name": "Van Halen"}]

    # Folder mode enforces MAX_NESTED
    d_nested = tmp_path / "many_zips"
    d_nested.mkdir()
    for i in range(4):
        (d_nested / f"part{i}.zip").write_bytes(_zip_bytes({"a.json": b"{}"}))
    monkeypatch.setattr(exports, "MAX_NESTED", 2)
    with pytest.raises(ValueError, match="too many zips"):
        exports.Export.from_path(d_nested)

    # Folder mode enforces MAX_ENTRIES (including non-read files)
    d_entries = tmp_path / "many_files"
    d_entries.mkdir()
    for i in range(6):
        (d_entries / f"f{i}.bin").write_bytes(b"x")
    monkeypatch.setattr(exports, "MAX_ENTRIES", 4)
    with pytest.raises(ValueError, match="too many files"):
        exports.Export.from_path(d_entries)


@pytest.mark.parametrize("files", [
    {"Spotify Account Data/Playlist1.json": b'{"playlists": 123}'},
    {"Spotify Account Data/Playlist1.json": b'{"playlists": [{"name": "P", "items": 123}]}'},
    {"Spotify Account Data/YourLibrary.json": b'{"tracks": 123, "artists": 456}'},
    {"Apple Music Activity/Apple Music Library Playlists.json":
     b'[{"Container Type": "Playlist", "Title": "P", "Playlist Item Identifiers": 42}]'},
    {"Library.xml": plistlib.dumps({
        "Major Version": 1,
        "Tracks": {"1": {"Track ID": 1, "Name": "Song", "Artist": "Band"}},
        "Playlists": 42,
    })},
    {"Library.xml": plistlib.dumps({
        "Major Version": 1,
        "Tracks": {"1": {"Track ID": 1, "Name": "Song", "Artist": "Band"}},
        "Playlists": [{"Name": "P", "Playlist Items": 42}],
    })},
])
def test_malformed_json_and_plist_containers_do_not_raise_typeerror(files):
    with exports.Export.from_files(files) as exp:
        lib = exports.read(exp)
    assert lib.service in ("spotify", "apple")


def test_nested_zip_spool_ram_cap_is_4mb():
    walk = exports._Walk()
    try:
        assert walk.temp.keywords.get("max_size") == 4 * 1024 * 1024
    finally:
        walk.stack.close()


# ---- Slice 2: bulk.py --------------------------------------------------------------------------------------------
class _SimpleYTM:
    def match(self, want: Track):
        vid = (want.title.replace(" ", "").lower() + "xxxxxxxxxxx")[:11]
        return Track(title=want.title, artists=want.artists, video_id=vid)

    def song(self, video_id: str):
        return Track(title=f"Song {video_id[:3]}", artists=["Band"], video_id=video_id)

    def artist(self, channel_id: str):
        return {"name": "The Artist", "radioId": "RDEM1", "songs": {"results": []}}


def _assert_all_closed(stores: list[Store]):
    assert stores, "expected at least one Store to be opened"
    for st in stores:
        with pytest.raises(Exception, match="closed"):
            st.db.execute("SELECT 1")


def test_bulk_run_closes_every_opened_store_on_normal_stopped_and_error_paths(deck_env, tmp_path):
    db_path = tmp_path / "bulk.db"
    # 1. Normal completion across multiple workers
    s = Store(db_path, account="owner")
    songs = [{"title": f"Song {i}", "artists": ["Band"]} for i in range(12)]
    iid = s.start_import("spotify", [("k1", "Mix", songs)], [], [])
    opened: list[Store] = []

    def track_open(account):
        st = Store(db_path, account=account)
        opened.append(st)
        return st

    assert bulk.run(iid, "owner", _SimpleYTM(), track_open, service.match_cached, sleep=lambda _: None) == "done"
    assert len(opened) >= 2, "expected coordinator + at least one worker Store"
    _assert_all_closed(opened)

    # 2. Stopped mid-import
    iid2 = s.start_import("spotify", [("k2", "Mix2", songs)], [], [])
    opened2: list[Store] = []
    stop = threading.Event()

    def track_open2(account):
        st = Store(db_path, account=account)
        opened2.append(st)
        return st

    def match_and_stop(y, st, t):
        stop.set()
        return service.match_cached(y, st, t)

    assert bulk.run(iid2, "owner", _SimpleYTM(), track_open2, match_and_stop, stop=stop, sleep=lambda _: None) == "matching"
    _assert_all_closed(opened2)

    # 3. Exception path where first open_store raises and fallback open_store marks failed
    db_path3 = tmp_path / "bulk3.db"
    s3 = Store(db_path3, account="owner")
    iid3 = s3.start_import("spotify", [("k3", "Mix3", songs[:1])], [], [])
    opened3: list[Store] = []
    attempts = [0]

    def fail_first_open(account):
        attempts[0] += 1
        if attempts[0] == 1:
            raise RuntimeError("boom on first open")
        st = Store(db_path3, account=account)
        opened3.append(st)
        return st

    assert bulk.run(iid3, "owner", _SimpleYTM(), fail_first_open, service.match_cached, sleep=lambda _: None) == "failed"
    assert len(opened3) == 1
    _assert_all_closed(opened3)


def test_bulk_final_batch_broken_tail_item_finishes_done_without_deadlock(deck_env, tmp_path):
    db_path = tmp_path / "tail_broken.db"
    s = Store(db_path, account="owner")
    songs = [{"title": f"Good {i}", "artists": ["Band"]} for i in range(bulk.BATCH)] + [
        {"title": "BrokenTail", "artists": ["Band"]},
    ]
    iid = s.start_import("spotify", [("k", "Mix", songs)], [], [])
    base = _SimpleYTM()

    class TailBrokenYTM(_SimpleYTM):
        def match(self, want: Track):
            if want.title == "BrokenTail":
                raise KeyError("contents")
            return base.match(want)

    waits: list[float] = []
    state = bulk.run(iid, "owner", TailBrokenYTM(), lambda a: Store(db_path, account=a),
                     service.match_cached, sleep=waits.append)
    assert state == "done"
    job = s.import_summary(iid)
    assert job["songs"]["matched"] == bulk.BATCH
    assert job["missed"] == ["BrokenTail — Band"]
    assert waits == []


def test_bulk_final_batch_outage_tail_item_finishes_done_as_unchecked(deck_env, tmp_path):
    db_path = tmp_path / "tail_outage.db"
    s = Store(db_path, account="owner")
    songs = [{"title": f"Good {i}", "artists": ["Band"]} for i in range(bulk.BATCH)] + [
        {"title": "OutageTail", "artists": ["Band"]},
    ]
    iid = s.start_import("spotify", [("k", "Mix", songs)], [], [])
    base = _SimpleYTM()

    class TailOutageYTM(_SimpleYTM):
        def match(self, want: Track):
            if want.title == "OutageTail":
                raise requests.ConnectionError("503 on one song")
            return base.match(want)

    waits: list[float] = []
    state = bulk.run(iid, "owner", TailOutageYTM(), lambda a: Store(db_path, account=a),
                     service.match_cached, sleep=waits.append)
    assert state == "done"
    job = s.import_summary(iid)
    assert job["songs"]["matched"] == bulk.BATCH
    assert job["missed"] == ["OutageTail — Band (not checked: YouTube Music kept failing; import again to retry)"]


def test_bulk_mid_import_full_outage_still_fails_without_marking_unchecked(deck_env, tmp_path, monkeypatch):
    monkeypatch.setattr(bulk, "GIVE_UP_AFTER", 3)
    db_path = tmp_path / "mid_outage.db"
    s = Store(db_path, account="owner")
    songs = [{"title": f"Good {i}", "artists": ["Band"]} for i in range(bulk.BATCH)] + [
        {"title": f"Down {i}", "artists": ["Band"]} for i in range(bulk.BATCH)
    ]
    iid = s.start_import("spotify", [("k", "Mix", songs)], [], [])
    base = _SimpleYTM()

    class MidOutageYTM(_SimpleYTM):
        def match(self, want: Track):
            if want.title.startswith("Down "):
                raise requests.ConnectionError("wifi dropped")
            return base.match(want)

    waits: list[float] = []
    state = bulk.run(iid, "owner", MidOutageYTM(), lambda a: Store(db_path, account=a),
                     service.match_cached, sleep=waits.append)
    assert state == "failed"
    job = s.import_summary(iid)
    assert job["songs"]["matched"] == bulk.BATCH
    assert job["missed"] == []
    assert "stopped answering" in job["error"]
    assert waits


def test_bulk_separates_broken_tries_from_outage_tries(deck_env, tmp_path):
    db_path = tmp_path / "separate_tries.db"
    s = Store(db_path, account="owner")
    songs = [{"title": "Good", "artists": ["Band"]}, {"title": "Flaky", "artists": ["Band"]}]
    iid = s.start_import("spotify", [("k", "Mix", songs)], [], [])
    base = _SimpleYTM()
    flaky_calls = [0]

    class FlakyYTM(_SimpleYTM):
        def match(self, want: Track):
            if want.title == "Flaky":
                flaky_calls[0] += 1
                if flaky_calls[0] <= 4:
                    raise requests.ConnectionError("blip")
                if flaky_calls[0] == 5:
                    raise KeyError("parse glitch")
            return base.match(want)

    state = bulk.run(iid, "owner", FlakyYTM(), lambda a: Store(db_path, account=a),
                     service.match_cached, sleep=lambda _: None)
    assert state == "done"
    job = s.import_summary(iid)
    assert job["songs"]["matched"] == 2
    assert job["missed"] == []


def test_bulk_treats_sqlite_operational_error_as_transient():
    assert bulk._transient(sqlite3.OperationalError("database is locked")) is True


def test_bulk_stop_wakes_backoff_immediately(deck_env, tmp_path):
    db_path = tmp_path / "stop_backoff.db"
    s = Store(db_path, account="owner")
    iid = s.start_import("spotify", [("k", "Mix", [{"title": "Wait", "artists": ["Band"]}])], [], [])
    stop = threading.Event()

    class AlwaysDownYTM(_SimpleYTM):
        def match(self, want: Track):
            raise requests.ConnectionError("offline")

    timer = threading.Timer(0.05, stop.set)
    timer.start()
    t0 = time.monotonic()
    try:
        state = bulk.run(iid, "owner", AlwaysDownYTM(), lambda a: Store(db_path, account=a),
                         service.match_cached, stop=stop)
    finally:
        timer.cancel()
    elapsed = time.monotonic() - t0
    assert state == "matching"
    assert elapsed < 1.0, f"stop did not wake backoff promptly: took {elapsed:.2f}s"


def test_bulk_dedupes_identical_songs_within_batch_and_avoids_double_xmatch_get(deck_env, tmp_path):
    db_path = tmp_path / "dedupe.db"
    s = Store(db_path, account="owner")
    panama = {"title": "Panama", "artists": ["Van Halen"], "spotify_id": "0abcdefghijklmnopqrstu"}
    iid = s.start_import(
        "spotify",
        [("p1", "Road", [panama]), ("p2", "Gym", [panama]), ("p3", "Car", [panama])],
        [panama],
        [],
    )
    match_calls = [0]
    base = _SimpleYTM()

    class CountingYTM(_SimpleYTM):
        def match(self, want: Track):
            match_calls[0] += 1
            return base.match(want)

    state = bulk.run(iid, "owner", CountingYTM(), lambda a: Store(db_path, account=a),
                     service.match_cached, sleep=lambda _: None)
    assert state == "done"
    assert match_calls[0] == 1, f"expected 1 lookup for 4 duplicate items in same batch, got {match_calls[0]}"
    job = s.import_summary(iid)
    assert (job["songs"]["matched"], job["likes"]["matched"]) == (3, 1)

    # Also verify _video and _artist call xmatch_get at most once per item
    iid2 = s.start_import(
        "youtube",
        [("p4", "YT", [{"title": "", "video_id": "zzzzzzzzzzz"}])],
        [],
        [{"name": "The Artist", "artist_id": "UCartist0000000000000001"}],
    )
    xmatch_gets: list[str] = []

    class CountingStore(Store):
        def xmatch_get(self, k: str):
            xmatch_gets.append(k)
            return super().xmatch_get(k)

    assert bulk.run(iid2, "owner", CountingYTM(), lambda a: CountingStore(db_path, account=a),
                    service.match_cached, sleep=lambda _: None) == "done"
    assert xmatch_gets.count("vid:zzzzzzzzzzz") == 1
    assert xmatch_gets.count("channel:UCartist0000000000000001") == 1


# ---- Slice 3: importer.py ----------------------------------------------------------------------------------------
@pytest.mark.parametrize("exc", [
    "429",
    "500",
    "502",
    "503",
    "conn",
    "timeout",
])
def test_importer_read_link_maps_ytm_outages_to_unreachable(exc):
    from ytmusicapi.exceptions import YTMusicServerError

    errors = {
        "429": YTMusicServerError("Server returned HTTP 429: Too Many Requests."),
        "500": YTMusicServerError("Server returned HTTP 500: Internal Server Error."),
        "502": YTMusicServerError("Server returned HTTP 502: Bad Gateway."),
        "503": YTMusicServerError("Server returned HTTP 503: Service Unavailable."),
        "conn": requests.ConnectionError("connection reset"),
        "timeout": requests.Timeout("timed out"),
    }

    class OutageYTM:
        def playlist_tracks(self, playlist_id, limit=100):
            raise errors[exc]

    with pytest.raises(Unreachable, match="YouTube Music"):
        importer.read_link("https://music.youtube.com/playlist?list=PLoutage123", OutageYTM())


def test_importer_read_link_still_maps_400_and_404_to_not_shared():
    from ytmusicapi.exceptions import YTMusicServerError

    for code in (400, 404):
        class MissingYTM:
            def playlist_tracks(self, playlist_id, limit=100, _code=code):
                raise YTMusicServerError(f"Server returned HTTP {_code}: Not Found.")

        with pytest.raises(ValueError) as e:
            importer.read_link("https://music.youtube.com/playlist?list=PLmissing123", MissingYTM())
        assert str(e.value) == importer.YT_NOT_SHARED


def test_importer_fill_closes_fallback_store_when_initial_open_fails(tmp_path):
    db_path = tmp_path / "fill_fallback.db"
    s = Store(db_path)
    pid = s.create_playlist("Locked", state="importing")
    opened: list[Store] = []
    calls = [0]

    def open_store():
        calls[0] += 1
        if calls[0] == 1:
            raise RuntimeError("database is locked")
        st = Store(db_path)
        opened.append(st)
        return st

    importer.fill(open_store, _SimpleYTM(), pid, [Track(title="Alpha", artists=["Band"])])
    assert s.playlist_meta(pid)["state"] == "failed"
    assert len(opened) == 1
    _assert_all_closed(opened)


def test_importer_fill_fast_paths_already_resolved_youtube_tracks_in_one_transaction(tmp_path, monkeypatch):
    db_path = tmp_path / "yt_fast.db"
    s = Store(db_path)
    pid = s.create_playlist("YT Big", source="youtube", state="importing")
    wanted = [Track(title=f"Track {i}", artists=["Artist"], video_id=f"v{i:010d}") for i in range(50)]
    add_calls: list[int] = []
    opened: list[Store] = []

    class TrackingStore(Store):
        def add_playlist_items(self, playlist_id, tracks):
            add_calls.append(len(tracks))
            return super().add_playlist_items(playlist_id, tracks)

    def open_store():
        st = TrackingStore(db_path)
        opened.append(st)
        return st

    def forbid_pool(*a, **k):
        raise AssertionError("ThreadPoolExecutor should not be created for already-resolved YouTube tracks")

    monkeypatch.setattr(importer, "ThreadPoolExecutor", forbid_pool)
    missed = importer.fill(open_store, _SimpleYTM(), pid, wanted)
    assert missed == []
    assert add_calls == [50], f"expected 1 batched transaction of 50 tracks, got {add_calls}"
    assert len(opened) == 1, f"expected 1 Store opened, got {len(opened)}"
    _assert_all_closed(opened)
    assert s.playlist_meta(pid)["state"] == "ready"
    assert [i["track"]["video_id"] for i in s.playlist_items(pid)] == [t.video_id for t in wanted]

    # Deleted playlist on fast-path leaves no orphans and still closes Store
    pid2 = s.create_playlist("Gone", source="youtube", state="importing")
    s.delete_playlist(pid2)
    opened2: list[Store] = []

    def open_store2():
        st = TrackingStore(db_path)
        opened2.append(st)
        return st

    assert importer.fill(open_store2, _SimpleYTM(), pid2, wanted[:3]) == []
    assert s.playlist_items(pid2) == []
    _assert_all_closed(opened2)


# ---- Slice 4: spotify.py & apple.py ------------------------------------------------------------------------------
def _spotify_html(entity, *, tag_attrs='id="__NEXT_DATA__" type="application/json"'):
    data = {"props": {"pageProps": {"state": {"data": {"entity": entity}}}}}
    return f"<html><script {tag_attrs}>{json.dumps(data, ensure_ascii=False)}</script></html>"


@pytest.mark.parametrize("status", [403, 404])
def test_spotify_fetch_maps_403_and_404_to_not_shared_before_raise_for_status(status, monkeypatch):
    class ErrResp:
        status_code = status
        content = b"<html>error</html>"
        text = "<html>error</html>"

        def raise_for_status(self):
            raise requests.HTTPError(f"{status} Client Error")

    monkeypatch.setattr(spotify.requests, "get", lambda *a, **k: ErrResp())
    with pytest.raises(ValueError) as e:
        spotify.fetch("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M")
    assert str(e.value) == spotify.NOT_SHARED

    # Also via explicit fetch= adapter seam
    with pytest.raises(ValueError) as e2:
        spotify.fetch("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M", fetch=lambda *a, **k: ErrResp())
    assert str(e2.value) == spotify.NOT_SHARED


def test_spotify_fetch_maps_request_exception_to_unreachable_naming_spotify(monkeypatch):
    def down(*a, **k):
        raise requests.ConnectionError("reset")

    monkeypatch.setattr(spotify.requests, "get", down)
    with pytest.raises(Unreachable) as e:
        spotify.fetch("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M")
    assert str(e.value) == spotify.DOWN
    assert "Spotify" in str(e.value) and "YouTube" not in str(e.value)


def test_spotify_parse_embed_guards_non_str_subtitle_allows_nonce_and_decodes_utf8():
    html = _spotify_html(
        {
            "type": "playlist",
            "name": "Mix",
            "trackList": [
                {"title": "Track One", "subtitle": 12345, "uri": "spotify:track:7bxaFZ1O3cHkgLKMsdC3xR", "duration": 180000},
                {"title": "ROSÉ Track", "subtitle": "ROSÉ", "uri": "spotify:track:2sFepQNyl1WjpROruP8bJ0", "duration": 190000},
            ],
        },
        tag_attrs='type="application/json" nonce="abc123" id="__NEXT_DATA__"',
    )
    name, tracks, truncated = spotify.parse_embed(html)
    assert (name, truncated) == ("Mix", False)
    assert tracks[0].artists == [] and tracks[0].artist == ""
    assert tracks[1].title == "ROSÉ Track" and tracks[1].artists == ["ROSÉ"]

    # fetch() must decode UTF-8 from .content instead of trusting Latin-1 .text
    raw = html.encode("utf-8")

    class Latin1Resp:
        status_code = 200
        content = raw
        text = raw.decode("latin-1")

        def raise_for_status(self):
            pass

    _, fetched_tracks, _ = spotify.fetch(
        "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
        fetch=lambda *a, **k: Latin1Resp(),
    )
    assert fetched_tracks[1].artists == ["ROSÉ"]


def test_spotify_fetch_uses_pooled_session_byte_cap_and_timeout(monkeypatch):
    seen = {}
    closed = [False]

    class StreamResp:
        status_code = 200

        def __init__(self):
            self.headers = {}

        def iter_content(self, chunk_size=65536):
            yield b"x" * 2048

        def raise_for_status(self):
            pass

        def close(self):
            closed[0] = True

    class FakeSession:
        def get(self, url, **kw):
            seen["url"] = url
            seen.update(kw)
            return StreamResp()

    def fake_session(name, **kw):
        seen["pool_name"] = name
        return FakeSession()

    monkeypatch.setattr(http_pool, "thread_session", fake_session)
    monkeypatch.setattr(spotify, "MAX_BYTES", 1024)
    with pytest.raises(ValueError, match="exceeds limit"):
        spotify.fetch("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M")
    assert seen["pool_name"] == "spotify"
    assert seen["timeout"] == (5, 15)
    assert seen["stream"] is True
    assert closed[0] is True


def test_apple_parse_page_scopes_to_track_list_and_treats_bool_duration_as_none():
    data = [{"intent": {}, "data": {"sections": [
        {"id": "header", "items": [{"title": "Hits", "subtitleLinks": [{"title": "Apple Music"}]}]},
        {"id": "track-list", "items": [
            {"title": "Real Song", "artistName": "Band", "duration": True},
            {"title": "Second Song", "artistName": "Band", "duration": 180000},
        ]},
        {"id": "music-videos", "items": [
            {"title": "Promo Video", "artistName": "Band", "duration": 210000},
        ]},
        {"id": "you-might-also-like", "items": [
            {"title": "Recommended", "artistName": "Other", "duration": 200000},
        ]},
    ]}}]
    ld = {"@type": "MusicPlaylist", "name": "Hits"}
    html = (f'<script type="application/ld+json">{json.dumps(ld)}</script>'
            f'<script type="application/json" id="serialized-server-data">{json.dumps(data)}</script>')
    name, tracks = apple.parse_page(html)
    assert name == "Hits"
    assert [(t.title, t.duration) for t in tracks] == [("Real Song", None), ("Second Song", 180)]


@pytest.mark.parametrize("bad_link", [
    "https://music.apple.com/us/playlist/foo/..",
    "https://music.apple.com/us/playlist/../pl.abc",
    "https://music.apple.com/us/playlist/foo/pl.abc/..",
    "https://music.apple.com/us/playlist/foo/%2e%2e",
    "https://music.apple.com/us/album/..",
])
def test_apple_parse_link_rejects_dotdot_path_segments(bad_link):
    assert apple.parse_link(bad_link) is None


def test_apple_parse_page_inspects_all_ld_json_tags():
    data = [{"data": {"sections": [{"id": "track-list", "items": [
        {"title": "Song", "artistName": "Band", "duration": 180000},
    ]}]}}]
    # First tag is BreadcrumbList (no name), second is MusicPlaylist
    html1 = (
        '<script type="application/ld+json">{"@type": "BreadcrumbList", "itemListElement": []}</script>'
        '<script type="application/ld+json">{"@type": "MusicPlaylist", "name": "Evening Drive"}</script>'
        f'<script id="serialized-server-data">{json.dumps(data)}</script>'
    )
    assert apple.parse_page(html1)[0] == "Evening Drive"

    # First tag is invalid JSON, second is valid MusicAlbum
    html2 = (
        '<script type="application/ld+json">{broken json</script>'
        '<script type="application/ld+json">{"@type": "MusicAlbum", "name": "Rumours"}</script>'
        f'<script id="serialized-server-data">{json.dumps(data)}</script>'
    )
    assert apple.parse_page(html2)[0] == "Rumours"

    # First tag is Organization, second is MusicPlaylist -> prefers MusicPlaylist
    html3 = (
        '<script type="application/ld+json">{"@type": "Organization", "name": "Apple"}</script>'
        '<script type="application/ld+json">{"@type": "MusicPlaylist", "name": "Workout"}</script>'
        f'<script id="serialized-server-data">{json.dumps(data)}</script>'
    )
    assert apple.parse_page(html3)[0] == "Workout"


def test_apple_fetch_uses_pooled_session_byte_cap_timeout_and_unreachable(monkeypatch):
    seen = {}
    closed = [False]

    class StreamResp:
        status_code = 200

        def __init__(self):
            self.headers = {}

        def iter_content(self, chunk_size=65536):
            yield b"x" * 2048

        def raise_for_status(self):
            pass

        def close(self):
            closed[0] = True

    class FakeSession:
        def get(self, url, **kw):
            seen["url"] = url
            seen.update(kw)
            return StreamResp()

    def fake_session(name, **kw):
        seen["pool_name"] = name
        return FakeSession()

    monkeypatch.setattr(http_pool, "thread_session", fake_session)
    monkeypatch.setattr(apple, "MAX_BYTES", 1024)
    with pytest.raises(ValueError, match="exceeds limit"):
        apple.fetch("https://music.apple.com/us/playlist/mix/pl.abc")
    assert seen["pool_name"] == "apple"
    assert seen["timeout"] == (5, 15)
    assert seen["stream"] is True
    assert closed[0] is True

    # fetch= adapter seam + RequestException -> Unreachable
    def down(*a, **k):
        raise requests.ConnectionError("reset")

    with pytest.raises(Unreachable, match="Apple Music"):
        apple.fetch("https://music.apple.com/us/playlist/mix/pl.abc", fetch=down)


# ---- HTTP seam tests (server integration) ------------------------------------------------------------------------
def test_http_import_and_spotify_error_seams(deck_env, monkeypatch):
    from starlette.testclient import TestClient

    from tapedeck.server import create_app

    owner = "owner-token-0123456789"
    h = {"Authorization": f"Bearer {owner}"}
    with TestClient(create_app({"owner": owner, "agent": "agent-token-0123456789"}, prewarm=False)) as client:
        # 1. Nested zstd zip returns 400, never 500
        inner = _zip_bytes({"Apple Music Library Tracks.json": b"[]"})
        outer = _zstd_method_zip("Apple_Media_Services.zip", inner)
        r1 = client.post("/api/my/import", content=outer, headers={**h, "Content-Type": "application/zip"})
        assert r1.status_code == 400 and "error" in r1.json()

        # 2. Malformed JSON container {"playlists": 123} returns 400, never 500
        r2 = client.post(
            "/api/my/import",
            json={"files": {"Spotify Account Data/Playlist1.json": '{"playlists": 123}'}},
            headers=h,
        )
        assert r2.status_code == 400 and "error" in r2.json()

        # 3. GET /api/spotify network error reports Spotify (502), never YouTube
        def down(*a, **k):
            raise requests.ConnectionError("spotify unreachable")

        monkeypatch.setattr(spotify.requests, "get", down)
        r3 = client.get("/api/spotify?link=https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M", headers=h)
        assert r3.status_code == 502
        assert "Spotify" in r3.json()["error"] and "YouTube" not in r3.json()["error"]

        # 4. GET /api/spotify HTTP 404 reports private/deleted (400), not 502
        class NotFoundResp:
            status_code = 404
            content = b""
            text = ""

            def raise_for_status(self):
                raise requests.HTTPError("404 Not Found")

        monkeypatch.setattr(spotify.requests, "get", lambda *a, **k: NotFoundResp())
        r4 = client.get("/api/spotify?link=https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M", headers=h)
        assert r4.status_code == 400 and r4.json()["error"] == spotify.NOT_SHARED

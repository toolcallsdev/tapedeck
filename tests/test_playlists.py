"""Tapedeck's own playlists, and importing one from a YouTube Music, Spotify or Apple Music link."""
import json
import time

import pytest
from starlette.testclient import TestClient

from tapedeck import apple, importer, service, spotify
from tapedeck.models import Track
from tapedeck.server import create_app
from tapedeck.store import Store

A = {"video_id": "aaaaaaaaaaa", "title": "Song A", "artists": ["Artist A"]}
B = {"video_id": "bbbbbbbbbbb", "title": "Song B", "artists": ["Artist B"]}


def test_create_list_rename_delete(tmp_path):
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("Road trip")
    assert pid.startswith("td-")
    s.add_playlist_items(pid, [A, B])
    assert [(p["id"], p["name"], p["count"]) for p in s.playlists()] == [(pid, "Road trip", 2)]
    assert [i["track"]["video_id"] for i in s.playlist_items(pid)] == ["aaaaaaaaaaa", "bbbbbbbbbbb"]
    assert s.rename_playlist(pid, "Drive")
    assert s.playlist_meta(pid)["name"] == "Drive"
    assert s.delete_playlist(pid)
    assert s.playlists() == []
    assert s.playlist_items(pid) == [], "deleting a playlist removes its songs too"


def test_bulk_add_appends_after_existing_songs(tmp_path):
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("Mix")
    s.add_playlist_items(pid, [A])
    s.add_playlist_items(pid, [B, A])
    assert [i["track"]["title"] for i in s.playlist_items(pid)] == ["Song A", "Song B", "Song A"]


def test_a_song_added_at_the_end_is_the_last_one_also_while_an_import_adds_more(tmp_path):
    end = 1e9  # the slot every app sends for "at the end"
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("Mix", state="importing")
    s.add_playlist_items(pid, [A])
    s.add_playlist_item(pid, B, end)
    s.add_playlist_items(pid, [{**A, "video_id": f"import{n:05d}", "title": f"Import {n}"} for n in (1, 2)])
    for n in (1, 2):
        s.add_playlist_item(pid, {**B, "video_id": f"later{n:06d}", "title": f"Later {n}"}, end)
    assert [i["track"]["title"] for i in s.playlist_items(pid)] == ["Song A", "Song B", "Import 1", "Import 2", "Later 1", "Later 2"]
    s.add_playlist_item("navidrome1", A, end)  # its other songs are in Navidrome, which this can't see: the slot stays far away
    assert s.playlist_items("navidrome1")[0]["slot"] == end


def test_a_song_an_older_server_adds_is_the_last_one_too(tmp_path):
    """After going back to 0.6.0 or 0.5.2: they store the slot the apps send as it is, and sort by slot, then by id."""
    s, end = Store(tmp_path / "t.db"), 1e9
    pid = s.create_playlist("Mix")
    for n in (1, 2, 3):
        s.add_playlist_item(pid, {**A, "video_id": f"song{n:07d}", "title": f"Song {n}"}, end)
    s.db.execute("INSERT INTO playlist_items (account, playlist_id, slot, video_id, track, added) VALUES (?,?,?,?,?,?)",
                 (s.account, pid, end, B["video_id"], json.dumps(B), time.time()))
    s.db.commit()
    assert [i["track"]["title"] for i in s.playlist_items(pid)] == ["Song 1", "Song 2", "Song 3", "Song B"]


def test_playlists_are_per_account(tmp_path):
    mine = Store(tmp_path / "t.db")
    theirs = Store(tmp_path / "t.db", account="sam")
    pid = mine.create_playlist("Mine")
    assert theirs.playlists() == []
    assert theirs.playlist_meta(pid) is None
    assert not theirs.delete_playlist(pid)
    assert len(mine.playlists()) == 1


def _apple_page(items, name="Today’s Hits"):
    """The shape of a public music.apple.com playlist page (probe 2026-12-07), trimmed to what the parser reads."""
    data = [{"intent": {}, "data": {"sections": [
        {"id": "header", "items": [{"title": name, "subtitleLinks": [{"title": "Apple Music"}]}]},
        {"id": "track-list", "items": items},
    ]}}]
    ld = {"@type": "MusicPlaylist", "name": name, "numTracks": len(items)}
    # Raw UTF-8 like the real page (json.dumps would otherwise escape é as é and hide encoding bugs).
    return (f'<html><script type="application/ld+json">{json.dumps(ld, ensure_ascii=False)}</script>'
            f'<script type="application/json" id="serialized-server-data">{json.dumps(data, ensure_ascii=False)}</script></html>')


def _apple_item(title, artist, links, ms):
    return {"title": title, "artistName": artist, "subtitleLinks": [{"title": x} for x in links], "duration": ms,
            "trackNumber": 1, "id": "x"}


def test_apple_page_gives_name_songs_artists_and_durations():
    html = _apple_page([_apple_item("BbY WOW", "KAROL G, Judeline & rusowsky", ["KAROL G", "Judeline", "rusowsky"], 225835),
                        _apple_item("Golden", "HUNTR/X", ["HUNTR/X"], 194000)])
    name, tracks = apple.parse_page(html)
    assert name == "Today’s Hits"
    assert [(t.title, t.artists, t.duration) for t in tracks] == [
        ("BbY WOW", ["KAROL G", "Judeline", "rusowsky"], 226), ("Golden", ["HUNTR/X"], 194)]


def test_apple_page_without_data_says_so():
    with pytest.raises(ValueError, match="Apple Music"):
        apple.parse_page("<html>sign in</html>")


@pytest.mark.parametrize(("link", "want"), [
    ("https://music.youtube.com/playlist?list=PLabc_123-XYZ&si=foo", ("youtube", "PLabc_123-XYZ")),
    ("https://www.youtube.com/playlist?list=OLAK5uy_abc", ("youtube", "OLAK5uy_abc")),
    ("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=1", ("spotify", "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=1")),
    ("https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb", ("apple", "https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb")),
    ("https://music.apple.com/gb/album/some-album/1440857781", ("apple", "https://music.apple.com/gb/album/some-album/1440857781")),
    ("music.youtube.com/playlist?list=PLabc_123-XYZ", ("youtube", "PLabc_123-XYZ")),
    ("Listen to this: https://youtube.com/playlist?list=PLabc_123-XYZ&si=x", ("youtube", "PLabc_123-XYZ")),
    ("https://youtu.be/dQw4w9WgXcQ?si=x&list=PLabc_123-XYZ", ("youtube", "PLabc_123-XYZ")),
    ("https://music.youtube.com/browse/VLPLabc_123-XYZ", ("youtube", "PLabc_123-XYZ")),
    ("music.apple.com/gb/album/some-album/1440857781", ("apple", "music.apple.com/gb/album/some-album/1440857781")),
    ("(music.youtube.com/playlist?list=PLabc_123-XYZ)", ("youtube", "PLabc_123-XYZ")),
    ("Music.Apple.com/US/Album/some-album/1440857781", ("apple", "Music.Apple.com/US/Album/some-album/1440857781")),
    ("https://evil.example/?youtube.com/playlist?list=PLabc", None),
    ("https://youtube.com/playlist?v=1&x-list=PLabc", None),
    ("https://evil.example/a+youtube.com/playlist?list=PLabc", None),
    ("https://evil.example/?u=music.apple.com/us/album/x/123", None),
    ("https://user:music.apple.com/us/album/x/123", None),
    ("https://youtu.be/dQw4w9WgXcQ", None),
    ("https://notyoutube.com/playlist?list=PLabc", None),
    ("https://example.com/youtube.com/playlist?list=PLabc", None),
    ("https://notmusic.apple.com/gb/album/some-album/1440857781", None),
    ("taylor swift", None),
    ("https://example.com/playlist?list=PLabc", None),
])
def test_link_kinds(link, want):
    assert importer.classify(link) == want


def test_a_long_text_of_almost_links_is_read_at_once():
    began = time.monotonic()
    for part in ("!youtube.com/playlist?", " youtube.com/watch?", " youtu.be/a?", " https://youtube.com/playlist?", " music.apple.com/us/album/"):
        assert importer.classify(part * 6000) is None
    assert time.monotonic() - began < 1


def test_apple_links_are_fetched_in_lower_case():
    assert apple.parse_link("Music.Apple.com/US/Album/Some-Album/1440857781") == "https://music.apple.com/us/album/Some-Album/1440857781"


@pytest.mark.parametrize("ref", ["LM", "lm"])
def test_liked_music_says_why_its_link_cant_be_read(ref):
    with pytest.raises(ValueError, match="Liked Music is private"):
        importer.read_link(f"music.youtube.com/playlist?list={ref}", None)


class FakeYTM:
    def __init__(self):
        self.searched = []

    def playlist_tracks(self, playlist_id, limit=100):
        assert limit >= 500, "an import asks for the whole playlist, not the first 100"
        return {"title": "YT Mix"}, [Track(title="One", artists=["X"], video_id="ooooooooooo")]

    def match(self, want):
        self.searched.append(want.title)
        if want.title == "Nowhere":
            return None
        return Track(title=want.title, artists=want.artists, video_id=(want.title[:1] * 11))


def test_read_youtube_link_needs_no_matching():
    src, name, tracks, truncated = importer.read_link("https://music.youtube.com/playlist?list=PLx", FakeYTM())
    assert (src, name, [t.video_id for t in tracks], truncated) == ("youtube", "YT Mix", ["ooooooooooo"], False)


def test_import_matches_in_source_order_and_counts_misses(tmp_path):
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("From Apple", source="apple", state="importing")
    wanted = [Track(title=t, artists=["Band"]) for t in ("Alpha", "Nowhere", "Beta", "Gamma")]
    missed = importer.fill(lambda: Store(tmp_path / "t.db"), FakeYTM(), pid, wanted)
    assert missed == ["Nowhere — Band"]
    assert [i["track"]["title"] for i in s.playlist_items(pid)] == ["Alpha", "Beta", "Gamma"]
    meta = s.playlist_meta(pid)
    assert meta["state"] == "ready"
    assert meta["missed"] == ["Nowhere — Band"]


def test_filling_a_stopped_import_again_adds_only_the_rest(tmp_path):
    s = Store(tmp_path / "t.db")
    pid = s.create_playlist("From Apple", source="apple", state="importing")
    wanted = [Track(title=t, artists=["Band"]) for t in ("Alpha", "Beta", "Alpha", "Gamma")]
    importer.fill(lambda: Store(tmp_path / "t.db"), FakeYTM(), pid, wanted[:2])
    importer.fill(lambda: Store(tmp_path / "t.db"), FakeYTM(), pid, wanted)
    assert [i["track"]["title"] for i in s.playlist_items(pid)] == ["Alpha", "Beta", "Alpha", "Gamma"], "a song twice in the source too"


# ---- over HTTP ------------------------------------------------------------------------------------------------------
OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
H = {"Authorization": f"Bearer {OWNER}"}


@pytest.fixture
def client(deck_env):
    deck_env.playlist_tracks = lambda pid, limit=100: ({"title": "Gym"}, [
        Track(title="Lift", artists=["X"], video_id="lllllllllll"), Track(title="Run", artists=["Y"], video_id="rrrrrrrrrrr")])
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c


def test_http_create_rename_add_delete(client):
    pid = client.post("/api/my/playlists", json={"name": "Chill"}, headers=H).json()["id"]
    assert client.post(f"/api/playlists/{pid}/items", json={"track": A}, headers=H).status_code == 201
    assert client.put(f"/api/my/playlists/{pid}", json={"name": "Calm"}, headers=H).status_code == 200
    got = client.get(f"/api/my/playlists/{pid}", headers=H).json()
    assert (got["name"], [i["track"]["title"] for i in got["items"]]) == ("Calm", ["Song A"])
    assert [p["count"] for p in client.get("/api/my/playlists", headers=H).json()] == [1]
    assert client.delete(f"/api/my/playlists/{pid}", headers=H).status_code == 200
    assert client.get(f"/api/my/playlists/{pid}", headers=H).status_code == 404


def test_http_head_only_looks_at_a_playlist(client):
    pid = client.post("/api/my/playlists", json={"name": "Chill"}, headers=H).json()["id"]
    assert client.head(f"/api/my/playlists/{pid}", headers=H).status_code == 200
    assert client.get(f"/api/my/playlists/{pid}", headers=H).status_code == 200


def test_list_says_which_playlists_hold_a_song(client):
    """?has=<video id>: the "Add to playlist" menu ticks the playlists that already hold the song."""
    road = client.post("/api/my/playlists", json={"name": "Road"}, headers=H).json()["id"]
    gym = client.post("/api/my/playlists", json={"name": "Gym"}, headers=H).json()["id"]
    assert client.post(f"/api/playlists/{road}/items", json={"track": A}, headers=H).status_code == 201
    # A second add of the same song (a quick double click, a lost tick) keeps one copy and answers with it.
    again = client.post(f"/api/playlists/{road}/items", json={"track": A}, headers=H)
    assert again.status_code == 201
    assert [i["track"]["video_id"] for i in client.get(f"/api/my/playlists/{road}", headers=H).json()["items"]] == [A["video_id"]]
    has = {p["id"]: p["has"] for p in client.get("/api/my/playlists", params={"has": A["video_id"]}, headers=H).json()}
    assert has == {road: True, gym: False}
    plain = client.get("/api/my/playlists", headers=H).json()
    assert all("has" not in p for p in plain), "without ?has= the rows stay as they were"


def test_http_import_youtube_link_fills_the_playlist(client):
    r = client.post("/api/my/playlists/import", json={"link": "https://music.youtube.com/playlist?list=PLgym"}, headers=H)
    assert r.status_code == 201
    body = r.json()
    assert (body["name"], body["state"]) == ("Gym", "importing")
    service.wait_imports()
    got = client.get(f"/api/my/playlists/{body['id']}", headers=H).json()
    assert got["state"] == "ready"
    assert [i["track"]["video_id"] for i in got["items"]] == ["lllllllllll", "rrrrrrrrrrr"]


def test_http_import_rejects_other_links_without_leaving_a_playlist(client):
    r = client.post("/api/my/playlists/import", json={"link": "https://example.com/x"}, headers=H)
    assert r.status_code == 400
    assert client.get("/api/my/playlists", headers=H).json() == []


def test_agents_cannot_see_or_make_playlists(client):
    ha = {"Authorization": f"Bearer {AGENT}"}
    assert client.get("/api/my/playlists", headers=ha).status_code == 403
    assert client.post("/api/my/playlists", json={"name": "x"}, headers=ha).status_code == 403


def test_apple_page_without_a_charset_keeps_accents(monkeypatch):
    """Apple sends no charset; decoding as Latin-1 turned ROSÉ into ROSÃ\x89, and the song then found no match."""
    html = _apple_page([_apple_item("new trick", "ROSÉ", ["ROSÉ"], 180000)], name="Today’s Hits").encode()

    class Resp:
        status_code = 200
        content = html
        encoding = "ISO-8859-1"
        text = html.decode("latin-1")

        def raise_for_status(self):
            pass

    monkeypatch.setattr(apple.requests, "get", lambda *a, **k: Resp())
    name, tracks = apple.fetch("https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb")
    assert (name, tracks[0].artists) == ("Today’s Hits", ["ROSÉ"])


def test_agents_cannot_read_rename_delete_or_import_a_playlist(client):
    pid = client.post("/api/my/playlists", json={"name": "Mine"}, headers=H).json()["id"]
    ha = {"Authorization": f"Bearer {AGENT}"}
    assert client.get(f"/api/my/playlists/{pid}", headers=ha).status_code == 403
    assert client.put(f"/api/my/playlists/{pid}", json={"name": "x"}, headers=ha).status_code == 403
    assert client.delete(f"/api/my/playlists/{pid}", headers=ha).status_code == 403
    assert client.post("/api/my/playlists/import", json={"link": "https://music.youtube.com/playlist?list=PLx"},
                       headers=ha).status_code == 403
    assert client.get(f"/api/my/playlists/{pid}", headers=H).json()["name"] == "Mine", "the owner's playlist is untouched"


# ---- private, deleted and un-shareable links get an answer a person can act on -----------------------------------
class PrivateYTM:
    def playlist_tracks(self, playlist_id, limit=100):
        # What ytmusicapi raises for a private or missing playlist (probe 2026-12-08).
        raise KeyError("Unable to find 'contents' using path ['contents', 'twoColumnBrowseResultsRenderer']")


def test_private_youtube_playlist_says_how_to_share_it():
    with pytest.raises(ValueError) as e:
        importer.read_link("https://music.youtube.com/playlist?list=PLzzzzzzzzzzzzzzzzzzzzzzzz", PrivateYTM())
    msg = str(e.value)
    assert "private" in msg and "doesn't exist" in msg
    assert "Public or Unlisted" in msg and "KeyError" not in msg and "contents" not in msg


def test_youtube_liked_music_link_is_explained():
    with pytest.raises(ValueError, match="Liked"):
        importer.read_link("https://music.youtube.com/playlist?list=LM", PrivateYTM())


def _spotify_error_page():
    data = {"props": {"pageProps": {"status": 404, "title": "Page not found", "description": "", "links": []}},
            "page": "/playlist/[id]"}
    return f'<script id="__NEXT_DATA__" type="application/json">{json.dumps(data)}</script>'


def test_private_spotify_playlist_says_make_public():
    with pytest.raises(ValueError) as e:
        spotify.parse_embed(_spotify_error_page())
    msg = str(e.value)
    assert "private" in msg and "Make public" in msg and "format" not in msg


def test_a_real_spotify_page_change_still_says_so():
    with pytest.raises(ValueError, match="format"):
        spotify.parse_embed("<html>no data at all</html>")


def test_spotify_liked_songs_link_is_explained():
    with pytest.raises(ValueError) as e:
        importer.read_link("https://open.spotify.com/collection/tracks", FakeYTM())
    assert "Liked Songs" in str(e.value)


def test_private_apple_playlist_says_how_to_share(monkeypatch):
    class R:
        status_code = 404
        content = b""
    monkeypatch.setattr(apple.requests, "get", lambda *a, **k: R())
    with pytest.raises(ValueError) as e:
        apple.fetch("https://music.apple.com/us/playlist/my-mix/pl.u-zzzzzzzzzzzzzz")
    assert "Share Playlist" in str(e.value) and "Copy Link" in str(e.value)

"""YouTube Music's own rows, as found on the live feed of 2026-12-21: "Covers and remixes" and "Trending songs for you"
held fan uploads, and "Trending now" was 12 music videos of 20, with 16:9 video stills for covers."""
import threading
import time

from tapedeck import service, ytm
from tapedeck.service import Deck
from tapedeck.ytm import YTM

SQUARE = [{"url": "https://lh3.googleusercontent.com/a=w226-h226-l90-rj"}]
STILL = [{"url": "https://i.ytimg.com/vi/x/hqdefault.jpg?sqp=1"}]


def _row(vid, title, artist, kind=None, thumbs=SQUARE):
    r = {"title": title, "videoId": vid, "artists": [{"name": artist, "id": f"UC{artist}"}], "thumbnails": thumbs}
    return {**r, "videoType": f"MUSIC_VIDEO_TYPE_{kind}"} if kind else r


class Api:
    """ytmusicapi's signed-out answers; `slow` makes every song search take that long."""

    def __init__(self, slow=0.0, explore=None):
        self.slow, self.searches, self.explore = slow, [], explore
        self.asked = 0

    def get_home(self, limit):
        return [{"title": "Covers and remixes", "contents": [
            _row("song0000001", "Dracula", "Tame Impala", "ATV"),
            _row("label000001", "Label upload", "Sony", "OFFICIAL_SOURCE_MUSIC"),
            _row("video000001", "Motion", "Jack Harlow", "OMV", STILL),
            _row("fan00000001", "Let Down (choir)", "Toony", "UGC", STILL),
            _row("label000002", "Fox BD (Lyric Video)", "BD", "OFFICIAL_SOURCE_MUSIC"),
            _row("card0000001", "Card song", "Joji"),                       # a card carries no videoType
            _row("card0000002", "I Took a Pill // Slowed", "Vinay", None, STILL)]}]

    def get_explore(self):
        self.asked += 1
        if self.explore is not None:
            return self.explore
        return {"trending": {"items": [_row("video000001", "Motion (Official Video)", "Jack Harlow", "OMV", STILL),
                                       _row("video000002", "Only a video", "Singer", "OMV", STILL),
                                       _row("video000003", "Fox BD - Klive [Official Music Video]", "BD628", "OMV", STILL),
                                       _row("label000003", "Fox BD [Official Music Video]", "BD", "OFFICIAL_SOURCE_MUSIC"),
                                       _row("song0000002", "Loser", "Tame Impala", "ATV")]}, "new_releases": []}

    def get_mood_categories(self):
        return {}

    def get_charts(self):
        return {}

    def search(self, query, filter=None, limit=5):
        self.searches.append(threading.current_thread().name)
        time.sleep(self.slow)
        return [_row("album000001", "Motion", "Jack Harlow")] if "Motion" in query else []


def _ytm(api):
    y = YTM(gap=0)
    y.api = api
    return y


def _ids(shelves):
    return [t.video_id for s in shelves for t in s["items"]]


def test_home_rows_hold_songs_not_videos_or_fan_uploads():
    assert _ids(_ytm(Api()).home()) == ["song0000001", "label000001", "card0000001"]


def test_trending_videos_become_their_album_track_and_uploads_are_dropped():
    got = {t.video_id: t for s in _ytm(Api()).catalog() for t in s["items"]}
    assert list(got) == ["album000001", "video000002", "song0000002"], \
        "Motion's album track; a video with no album track stays; an upload titled as a video goes"
    assert "googleusercontent" in got["album000001"].cover


def test_slow_lookups_do_not_hold_the_first_open(monkeypatch):
    monkeypatch.setattr(ytm, "VERSION_BUDGET", 0.2)
    y = _ytm(Api(slow=1.0))
    started = time.monotonic()
    first = _ids(y.catalog())
    assert time.monotonic() - started < 0.9 and "video000001" in first
    for _ in range(300):
        if "album000001" in _ids(y.catalog()):
            break
        time.sleep(0.01)
    assert "album000001" in _ids(y.catalog()), "the lookup finished behind it and the next feed has the song"


def test_a_new_listener_gets_the_songs_on_the_next_open_not_half_an_hour_later(deck_env, monkeypatch):
    monkeypatch.setattr(ytm, "VERSION_BUDGET", 0.05)
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    monkeypatch.setattr(service, "_ytm", _ytm(Api(slow=0.4)))

    def trending():
        return [t["video_id"] for s in Deck("owner").feed()["shelves"] if s["id"] == "catalog-trending" for t in s["items"]]
    assert "video000001" in trending()
    for _ in range(500):
        if "album000001" in trending():
            break
        time.sleep(0.01)
    assert "album000001" in trending()


def test_an_empty_answer_is_asked_again_not_kept_for_hours(monkeypatch):
    api = Api(explore={"trending": {"items": []}, "new_releases": []})
    y = _ytm(api)
    assert _ids(y.catalog()) == []
    api.explore = None
    monkeypatch.setattr(ytm, "CATALOG_RETRY", 0)
    assert "song0000002" in _ids(y.catalog())


def test_strangers_playlists_stay_off_the_home_and_youtube_musics_own_stay():
    class Lists(Api):
        def get_home(self, limit):
            return [{"title": "Playlists", "contents": [
                {"title": "Vibe", "playlistId": "PLfan", "description": "SHUBH9899 • 2M views", "thumbnails": SQUARE},
                {"title": "Throwback", "playlistId": "RDCLAK5uy_x", "description": "TLC, Usher", "thumbnails": SQUARE},
                {"title": "Trending 20", "playlistId": "OLAK5uy_x", "description": "Chart • YouTube Charts",
                 "thumbnails": SQUARE}]}]
    assert [t.title for s in _ytm(Lists()).home() for t in s["items"]] == ["Throwback", "Trending 20"]

"""The first feed of someone with history or picks took 43-47 s (measured 2026-12-21): it waited up to 35 s while songs from
Spotify and SoundCloud were looked up one by one on YouTube Music. It now comes without the rest, which follow."""
import random
import time

import pytest

from tapedeck import genius, service
from tapedeck.exports import Play
from tapedeck.genius import build
from tapedeck.service import Deck
from tapedeck.store import Store


def _spotify(seed):
    return [{"title": f"Find {seed['title']} {n}", "artists": [f"Found {seed['title']} {n}"]} for n in range(12)]


@pytest.fixture
def slow_lookups(deck_env, outside_fake, monkeypatch):
    """Six seeds, twelve Spotify songs each, 50 ms a lookup: 3.6 s in all."""
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    st = Store()
    for n in range(6):
        st.add_event({"title": f"S{n}", "artists": [f"A{n}"], "video_id": f"seed{n:07d}", "album": "LP"}, "finish")
    outside_fake.similar = lambda seed: {"spotify": _spotify(seed)}
    match = deck_env.match

    def slow(want):
        time.sleep(0.05)
        return match(want)
    deck_env.match = slow
    return deck_env


def _found(feed):
    return {t["title"].split()[1] for s in feed["shelves"] for t in s["items"] if t["title"].startswith("Find")}


def test_the_first_open_does_not_wait_and_the_full_feed_follows(slow_lookups, monkeypatch):
    monkeypatch.setattr(genius, "FIRST_BUDGET", 0.3, raising=False)
    started = time.monotonic()
    first = Deck("owner").feed()
    assert time.monotonic() - started < 2.0
    assert len(_found(first)) < 6
    for _ in range(1500):
        if service._feeds["owner"]["generated"] != first["generated"]:
            break
        time.sleep(0.01)
    assert len(_found(Deck("owner").feed())) == 6, "songs Spotify found for every seed are on the page"


def test_a_song_two_services_agree_on_counts_even_when_time_is_up(deck_env, monkeypatch):
    """Past the budget every later seed's Spotify answer was thrown away, though most of it needs no lookup."""
    monkeypatch.setattr(genius, "OUTSIDE_BUDGET", 0.0)
    st = Store()
    st.add_event({"title": "S", "artists": ["A"], "video_id": "seed0000001", "album": "LP"}, "finish")
    radio = deck_env.radio
    deck_env.radio = lambda vid, limit=25: time.sleep(0.05) or radio(vid)  # Spotify has answered by then; time is up
    third = radio("seed0000001")[3].to_dict()

    def outside(seed):
        return {"spotify": [{"title": third["title"], "artists": third["artists"]}]}

    def order(**kw):
        shelf = build(st, deck_env, set(), random.Random(1), **kw)["shelves"][0]
        return [t["video_id"] for t in shelf["items"]].index(third["video_id"])
    asked = []
    assert order(outside=outside, resolve=lambda t: asked.append(t)) < order()
    assert not asked


def test_the_full_feed_is_swapped_in_as_soon_as_it_is_built(slow_lookups, monkeypatch):
    """It used to wait for the feed after it to be built too, a whole build later."""
    monkeypatch.setattr(genius, "FIRST_BUDGET", 0.3)
    showing = []  # the feed on show each time a build starts
    real = service.build

    def build_noting(*a, **k):
        showing.append((service._feeds.get("owner") or {}).get("generated"))
        return real(*a, **k)
    monkeypatch.setattr(service, "build", build_noting)
    first = Deck("owner").feed()["generated"]
    for _ in range(3000):
        if len(showing) >= 3:
            break
        time.sleep(0.005)
    assert showing[:2] == [None, first] and showing[2] not in (None, first)


@pytest.mark.parametrize(("seconds", "lookups"), [(0, 3), (0.1, 1)], ids=["refused-at-once", "no-answer"])
def test_a_first_feed_does_not_ask_for_every_picked_artist_when_youtube_music_gives_none(deck_env, seconds, lookups):
    asked = []

    def artist(channel_id):
        asked.append(channel_id)
        time.sleep(seconds)  # a request nobody answers takes 30 s to fail
        raise ConnectionError("no answer")
    deck_env.artist = artist
    st = Store()
    st.set_picks([{"artist_id": f"UCartist{n:016d}", "name": f"Artist {n}"} for n in range(12)])
    build(st, deck_env, set(), random.Random(1), outside_budget=0.05)
    assert len(asked) == lookups


def test_picked_artists_a_first_feed_gave_up_on_are_in_the_full_one_that_follows(deck_env, monkeypatch):
    monkeypatch.setattr(service, "prefetch", lambda ids: 0)
    monkeypatch.setattr(genius, "FIRST_BUDGET", 0.05)
    asked = []

    def artist(channel_id):
        asked.append(channel_id)
        if len(asked) == 1:  # the server's Mac just woke up: one request times out, the next ones are answered
            time.sleep(0.1)
            raise ConnectionError("no answer")
        name = f"Artist {int(channel_id[-2:])}"
        return {"songs": {"results": [{"videoId": f"pick{channel_id[-7:]}", "title": f"Top of {name}", "artists": [{"name": name, "id": channel_id}],
                                       "album": {"name": "LP", "id": "MPREb_1"}, "duration": "3:20"}]}}
    deck_env.artist = artist
    Store().set_picks([{"artist_id": f"UCartist{n:016d}", "name": f"Artist {n}"} for n in range(12)])
    first = Deck("owner").feed()
    assert first["cold_start"]
    for _ in range(1500):
        if service._feeds["owner"]["generated"] != first["generated"]:
            break
        time.sleep(0.01)
    assert not Deck("owner").feed()["cold_start"], "it is built from the picked artists"


def test_a_first_feed_keeps_to_its_time_while_no_song_of_a_spotify_history_is_found(deck_env):
    asked = []
    st = Store()
    st.add_outside_plays("spotify", [Play(1_700_000_000.0 + n * 300, f"Song {n}", f"Artist {n}", None, 200_000) for n in range(30)])
    feed = build(st, deck_env, set(), random.Random(1), resolve=lambda t: asked.append(t) or time.sleep(0.1), outside_budget=0.05)
    assert (len(asked), feed["partial"]) == (1, True), "the full feed is built behind it"

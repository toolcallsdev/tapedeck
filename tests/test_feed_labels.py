"""A row may only say it is about you when it is. The owner's anonymous YouTube Music visitor gets everybody's home until
it has learned something, yet each of its rows said "tuned to your plays" (measured 2026-12-21: Christmas songs and
regional Mexican hits for a listener of SZA and Radiohead)."""
import random

from tapedeck.genius import build
from tapedeck.models import Track
from tapedeck.store import Store

TUNED = "From YouTube Music, tuned to your plays"


def _songs(*pairs):
    return [Track(title=t, artists=[a], video_id="".join(c for c in t.lower() if c.isalnum())[:11].ljust(11, "0"), album="LP")
            for t, a in pairs]


EVERYBODY = {"title": "Song mixes", "items": _songs(("Last Christmas", "Wham!"), ("Suzuki", "Fuerza Regida"),
                                                    ("No Scrubs", "TLC"), ("Sleigh Ride", "The Ronettes"))}
MINE = {"title": "Trending songs for you", "items": _songs(("Loser", "Mine"), ("Let It Happen", "Mine"), ("Elephant", "Mine"))}


def _rows(ytm, visitor_home, home=lambda limit=6: [EVERYBODY]):
    st = Store()
    for n in range(12):
        t = {"title": f"Played {n}", "artists": ["Mine"], "video_id": f"played{n:05d}", "album": "LP"}
        st.add_event(t, "play")
        st.add_event(t, "finish")
    ytm.home = home
    got = build(st, ytm, set(), random.Random(1), personal_home=lambda: list(visitor_home), catalog=ytm.catalog)
    return got["shelves"]


def test_a_visitor_that_gets_everybodys_home_is_not_called_personal(deck_env):
    rows = _rows(deck_env, [EVERYBODY])
    assert not [s for s in rows if s.get("subtitle") == TUNED]


def test_a_visitor_that_gets_nothing_leaves_everybodys_home(deck_env):
    assert "Trending songs" in [s["title"] for s in _rows(deck_env, [], home=lambda limit=6: [MINE])]


def test_a_row_the_visitor_alone_gets_with_artists_you_play_is_personal(deck_env):
    rows = _rows(deck_env, [EVERYBODY, MINE])
    assert [(s["title"], s["source"]) for s in rows if s.get("subtitle") == TUNED] == [("Trending songs for you", "youtube-visitor")]


def test_a_row_only_the_visitor_gets_without_your_artists_is_not_personal(deck_env):
    strangers = {"title": "Trending songs for you", "items": _songs(("Song A", "Nobody A"), ("Song B", "Nobody B"), ("Song C", "Nobody C"))}
    assert not [s for s in _rows(deck_env, [strangers]) if s.get("subtitle") == TUNED]


def test_no_title_is_on_the_page_twice_and_single_songs_are_not_called_mixes(deck_env):
    quick = {"title": "Quick picks", "items": _songs(("Pick A", "Mine"), ("Pick B", "Mine"), ("Pick C", "Mine"))}
    mixes = {"title": "Song mixes", "items": MINE["items"]}
    titles = [s["title"] for s in _rows(deck_env, [quick, mixes])]
    assert len(titles) == len(set(titles)) and "Quick picks" in titles
    assert "Song mixes" not in titles and "Songs for you" in titles


def test_every_row_says_where_it_comes_from(deck_env):
    rows = _rows(deck_env, [EVERYBODY, MINE])
    assert {s["source"] for s in rows} <= {"genius", "history", "youtube", "youtube-visitor"}
    assert next(s for s in rows if s["id"] == "genius-mix")["source"] == "genius"


def test_nothing_is_called_personal_when_it_cannot_be_compared_with_everybodys(deck_env):
    def down(limit=6):
        raise ConnectionError("no route")
    rows = _rows(deck_env, [MINE], home=down)
    assert [s for s in rows if s["source"] == "youtube-visitor"] and not [s for s in rows if s.get("subtitle") == TUNED]


def test_a_row_that_is_not_about_you_does_not_say_for_you(deck_env):
    strangers = {"title": "Trending songs for you", "items": _songs(("Song A", "Nobody A"), ("Song B", "Nobody B"), ("Song C", "Nobody C"))}
    titles = [s["title"] for s in _rows(deck_env, [strangers])]
    assert "Trending songs" in titles and "Trending songs for you" not in titles

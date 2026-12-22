"""Found on real feeds, 2026-12-21: "Flower In A Hurricane" twice in one row (one tagged "[From GTAVI: ...]"), "Collide" next
to its sped-up copy, singles offered as albums (9 of 12 on the live feed) and "new" releases almost two years old."""
import random
import time
from datetime import UTC, datetime

import pytest

from tapedeck.genius import build
from tapedeck.match import best, song_key
from tapedeck.models import Track
from tapedeck.store import Store


def _t(vid, title, artist="Band", album="LP", album_id="MPREb_lp"):
    return Track(title=title, artists=[artist], video_id=vid.ljust(11, "0"), album=album, album_id=album_id)


def _build(ytm, played=1, radio=(), history=(), **kw):
    st = Store()
    for n in range(played):
        t = {"title": f"Mine {n}", "artists": [f"Me {n}"], "video_id": f"mine{n:07d}", "album": "Own", "artist_id": f"UCme{n}"}
        st.add_event(t, "finish")
    for h in history:
        st.add_event({**h.to_dict()}, "finish")
    if radio:
        ytm.radio = lambda vid, limit=25: list(radio)
        ytm.artist_radio = lambda pid, limit=25: []
    return {s["id"]: s for s in build(st, ytm, set(), random.Random(1), **kw)["shelves"]}


def _titles(shelves):
    return [t["title"] for s in shelves.values() for t in s["items"] if t.get("video_id")]


@pytest.mark.parametrize("tag", ["[From GTAVI: Original Score]", "(from GTAVI: The Album)", "(From F1® The Movie)",
                                 '(From "Black Panther: The Album")'])
def test_the_album_or_film_a_song_is_from_does_not_make_it_another_song(tag):
    assert song_key(_t("a", f"Flower {tag}")) == song_key(_t("b", "Flower"))
    assert best(_t("a", f"Flower {tag}"), [_t("b", "Flower")])


def test_a_place_in_a_title_is_still_part_of_it():
    assert song_key(_t("a", "Letter (From Rome)")) != song_key(_t("b", "Letter"))


ALTERED = [_t("alt1", "Collide (Sped Up Remix)"), _t("alt2", "Cry (Slowed + Reverb)"), _t("alt3", "Lovefool (8D Audio)"),
           _t("alt4", "Hello (Karaoke Version)"), _t("alt5", "Wasted (nightcore)")]


def test_altered_copies_are_left_out_and_real_versions_are_not(deck_env):
    real = [_t("r1", "Nasheed (Vocals Only)"), _t("r2", "Chan Chan (Live)"), _t("r3", "Dancin (Krono Remix)")]
    got = _titles(_build(deck_env, radio=ALTERED + real))
    assert not {t.title for t in ALTERED} & set(got)
    assert {t.title for t in real} <= set(got)


def test_someone_who_plays_slowed_songs_still_gets_them(deck_env):
    mine = [_t(f"slow{n}", f"Night {n} (Slowed + Reverb)", f"DJ {n}") for n in range(3)]
    got = _titles(_build(deck_env, radio=ALTERED, history=mine))
    assert "Cry (Slowed + Reverb)" in got and "Hello (Karaoke Version)" not in got


def test_a_single_is_not_an_album_and_an_album_is_offered_once(deck_env):
    radio = [_t("s1", "Broken Clocks", "SZA", "Broken Clocks", "MPREb_single"), _t("s2", "Kill Bill", "SZA", "SOS", "MPREb_sos1"),
             _t("s3", "Snooze", "SZA", "SOS", "MPREb_sos2"), _t("s4", "Flower (from GTAVI: The Album)", "X", "Flower", "MPREb_fl")]
    assert [a["title"] for a in _build(deck_env, radio=radio)["albums-for-you"]["items"]] == ["SOS"]


def _releases(ytm, monkeypatch, month, played=1):
    monkeypatch.setattr(time, "time", lambda: datetime(2026, month, 15, tzinfo=UTC).timestamp())
    ytm.artist = lambda cid: {"name": "Me", "singles": {"results": [
        {"title": f"{y} by {cid}", "year": str(y), "browseId": f"MPREb_{cid}{y}", "thumbnails": []} for y in (2026, 2025, 2024)]}}
    return [a["title"] for a in _build(ytm, played)["new-releases"]["items"]]


def test_new_releases_are_from_this_year(deck_env, monkeypatch):
    assert _releases(deck_env, monkeypatch, month=12) == ["2026 by UCme0"]


def test_early_in_the_year_last_years_releases_are_still_new(deck_env, monkeypatch):
    assert _releases(deck_env, monkeypatch, month=2) == ["2026 by UCme0", "2025 by UCme0"]


def test_new_releases_look_at_more_than_the_five_artists_the_feed_is_seeded_from(deck_env, monkeypatch):
    got = _releases(deck_env, monkeypatch, month=12, played=10)
    assert len([t for t in got if t.startswith("2026")]) >= 8


def test_new_to_you_reaches_past_one_artist(deck_env):
    def artist(cid):
        if cid.startswith("UCme"):
            return {"related": {"results": [{"browseId": f"UCnear{cid[-1]}{i}", "title": f"Near {cid[-1]}{i}"} for i in range(4)]}}
        return {"songs": {"results": [{"videoId": f"{cid[-4:]}{i}".ljust(11, "0"), "title": f"Song {cid[-2:]} {i}",
                                       "artists": [{"name": cid, "id": cid}], "album": {"name": "LP", "id": "MPREb_x"}}
                                      for i in range(5)]}}
    deck_env.artist = artist
    row = _build(deck_env, played=3)["new-to-you"]
    assert len({t["artists"][0][-2] for t in row["items"]}) == 3, "artists near each of the three you play"
    assert len(row["items"]) >= 12


def test_a_compilation_is_one_card_whoever_leads_its_songs(deck_env):
    radio = [_t("c1", "New Rules", "Dua Lipa", "Pop Hits", "MPREb_hits"), _t("c2", "Juice", "Lizzo", "Pop Hits", "MPREb_hits")]
    assert [a["title"] for a in _build(deck_env, radio=radio)["albums-for-you"]["items"]] == ["Pop Hits"]


def test_a_release_under_two_ids_is_shown_once(deck_env):
    year = str(time.gmtime().tm_year)
    deck_env.artist = lambda cid: {"name": "Me", "singles": {"results": [
        {"title": "Hummer", "year": year, "browseId": f"MPREb_{n}", "thumbnails": []} for n in range(2)]}}
    assert [a["title"] for a in _build(deck_env)["new-releases"]["items"]] == ["Hummer"]


def test_new_to_you_names_only_artists_that_led_somewhere(deck_env):
    def artist(cid):
        if cid == "UCme1":
            return {"related": {"results": [{"browseId": "UCnear", "title": "Near"}]}}
        if cid == "UCnear":
            return {"songs": {"results": [{"videoId": f"nearsong{i:03d}", "title": f"N{i}", "artists": [{"name": "Near", "id": cid}],
                                           "album": {"name": "LP", "id": "MPREb_x"}} for i in range(3)]}}
        return {}
    deck_env.artist = artist
    assert _build(deck_env, played=3)["new-to-you"]["subtitle"] == "Artists you haven't played, near Me 1"

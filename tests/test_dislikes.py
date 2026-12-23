""""Don't recommend this" (owner request 2026-12-22): a disliked song leaves everything Tapedeck recommends on the very
next answer, the list of them can be read, and each can be taken back. Everything here goes through HTTP."""
import pytest
from starlette.testclient import TestClient

from tapedeck.server import create_app
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
A = {"video_id": "aaaaaaaaaaa", "title": "Song A", "artists": ["Artist A"], "album": "First", "duration": 200}
B = {"video_id": "bbbbbbbbbbb", "title": "Song B", "artists": ["Artist B"], "duration": 180}


@pytest.fixture
def client(deck_env):
    with TestClient(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)) as c:
        yield c


@pytest.fixture
def sara(client):
    return Store().add_account("sara")


def call(client, method, path, body=None, token=OWNER):
    return client.request(method, path, headers={"Authorization": f"Bearer {token}"}, **({} if body is None else {"json": body}))


def say(client, event, track, token=OWNER):
    r = call(client, "POST", "/api/events", {"track": track, "event": event}, token)
    assert r.status_code == 200, r.text


def dislikes(client, token=OWNER, query=""):
    r = call(client, "GET", f"/api/dislikes{query}", token=token)
    assert r.status_code == 200, r.text
    return r.json()


def test_the_list_has_your_disliked_songs_newest_first(client, sara):
    assert dislikes(client) == []
    say(client, "dislike", A)
    say(client, "dislike", B)
    got = dislikes(client)
    assert [d["track"]["title"] for d in got] == ["Song B", "Song A"]
    assert got[1]["track"]["artists"] == ["Artist A"] and got[1]["track"]["video_id"] == A["video_id"]
    assert set(got[0]) == {"at", "track"} and got[0]["at"] >= got[1]["at"] > 1_700_000_000
    assert [d["track"]["title"] for d in dislikes(client, query="?limit=1")] == ["Song B"]
    assert call(client, "GET", "/api/dislikes?limit=x").status_code == 400
    assert dislikes(client, sara) == [], "everyone has their own"


def test_taking_one_back_leaves_no_opinion_even_when_it_was_liked_before(client):
    say(client, "like", A)
    say(client, "dislike", A)
    assert call(client, "GET", "/api/likes").json() == [], "a liked song that is disliked is no longer liked"
    r = call(client, "DELETE", f"/api/dislikes/{A['video_id']}")
    assert (r.status_code, r.json()) == (200, {"removed": 1})
    assert dislikes(client) == [] and call(client, "GET", "/api/likes").json() == []
    for vid in (A["video_id"], B["video_id"], "nonsense"):
        assert call(client, "DELETE", f"/api/dislikes/{vid}").status_code == 404
    say(client, "like", A)  # a like is not a dislike to take back
    assert call(client, "DELETE", f"/api/dislikes/{A['video_id']}").status_code == 404
    assert [t["title"] for t in call(client, "GET", "/api/likes").json()] == ["Song A"]


def test_nobody_takes_back_another_persons_and_agents_get_nothing(client, sara):
    say(client, "dislike", A)
    assert call(client, "DELETE", f"/api/dislikes/{A['video_id']}", token=sara).status_code == 404
    assert call(client, "GET", "/api/dislikes", token=AGENT).status_code == 403
    assert call(client, "DELETE", f"/api/dislikes/{A['video_id']}", token=AGENT).status_code == 403
    assert len(dislikes(client)) == 1


# ---- it leaves what is recommended, at once ------------------------------------------------------
def another_upload(track):
    """The same song under another id: the music video of an album track."""
    return {"video_id": "otherUpload", "title": f"{track['title']} (Official Video)", "artists": track["artists"]}


def feed_songs(client, token=OWNER):
    r = call(client, "GET", "/api/feed", token=token)
    assert r.status_code == 200, r.text
    return {t["video_id"]: t for s in r.json()["shelves"] for t in s["items"] if t.get("video_id")}


@pytest.fixture
def listener(client):
    """The owner has played two songs through, so the feed has mixes and radios of theirs."""
    for t in (A, B):
        say(client, "play", t)
        say(client, "finish", t)
    return client


@pytest.mark.parametrize("same", [lambda t: t, another_upload], ids=["itself", "another upload"])
def test_a_disliked_song_is_gone_from_the_next_feed_and_undo_brings_it_back(listener, same):
    before = feed_songs(listener)
    song = next(t for t in before.values() if t["title"].startswith("Radio "))
    said = same(song)
    say(listener, "dislike", said)
    after = feed_songs(listener)
    assert song["video_id"] not in after and len(after) > 5, "only that song goes"
    call(listener, "DELETE", f"/api/dislikes/{said['video_id']}")
    assert feed_songs(listener)[song["video_id"]]["liked"] is False


def test_a_row_named_after_a_disliked_song_goes_with_it(listener):
    def titles():
        return [s["title"] for s in call(listener, "GET", "/api/feed").json()["shelves"]]
    assert "Because you played Song A" in titles()
    say(listener, "dislike", A)
    assert not any("Song A" in t for t in titles()) and "Because you played Song B" in titles()


@pytest.mark.parametrize("path", ["/api/radio/ccccccccccc", "/api/autoplay/ccccccccccc?limit=25"])
@pytest.mark.parametrize("same", [lambda t: t, another_upload], ids=["itself", "another upload"])
def test_a_disliked_song_is_gone_from_the_next_radio_and_autoplay(client, path, same):
    def songs():
        return {t["video_id"]: t for t in call(client, "GET", path).json()}
    song = next(t for t in songs().values() if t["title"].startswith("Radio "))
    said = same(song)
    say(client, "dislike", said)
    after = songs()
    assert song["video_id"] not in after and len(after) > 3
    call(client, "DELETE", f"/api/dislikes/{said['video_id']}")
    assert songs()[song["video_id"]]["liked"] is False


@pytest.mark.parametrize("path", ["/api/radio/ccccccccccc", "/api/autoplay/ccccccccccc?limit=25"])
def test_a_spotify_suggestion_that_is_a_disliked_song_stays_away_too(client, outside_fake, path):
    outside_fake.votes = {"spotify": [{"title": "Unloved", "artists": ["Somebody"], "spotify_id": "1" * 22}]}

    def titles():
        return [t["title"] for t in call(client, "GET", path).json()]
    assert "Unloved" in titles()
    say(client, "dislike", {"video_id": "otherUpload", "title": "Unloved", "artists": ["Somebody"]})
    assert "Unloved" not in titles()


@pytest.mark.parametrize("path", ["/api/radio/ccccccccccc", "/api/autoplay/ccccccccccc?limit=25"])
def test_the_last_word_on_a_song_counts_for_all_its_uploads(client, path):
    song = next(t for t in call(client, "GET", "/api/radio/ccccccccccc").json() if t["title"].startswith("Radio "))

    def there():
        return any(t["video_id"] == song["video_id"] for t in call(client, "GET", path).json())
    say(client, "dislike", another_upload(song))
    say(client, "like", song)
    assert there(), "liked since, so it is wanted"
    say(client, "dislike", another_upload(song))
    assert not there()


def test_it_stays_in_playlists_and_search(client):
    pid = call(client, "POST", "/api/my/playlists", {"name": "Mine"}).json()["id"]
    hit = call(client, "GET", "/api/search?q=x").json()[0]
    call(client, "POST", f"/api/playlists/{pid}/items", {"track": hit})
    say(client, "dislike", hit)
    assert hit["video_id"] in [t["video_id"] for t in call(client, "GET", "/api/search?q=x").json()]
    assert [i["track"]["video_id"] for i in call(client, "GET", f"/api/my/playlists/{pid}").json()["items"]] == [hit["video_id"]]


def test_what_one_person_or_an_agent_gets_says_nothing_about_anothers_dislikes(listener, sara):
    paths = ("/api/radio/ccccccccccc", "/api/feed")
    before = {(p, t): call(listener, "GET", p, token=t).json() for p in paths for t in (sara, AGENT)}
    songs = [t for s in before["/api/feed", AGENT]["shelves"] for t in s["items"] if t.get("video_id")]
    say(listener, "dislike", before["/api/radio/ccccccccccc", AGENT][2])
    say(listener, "dislike", songs[0])
    for (path, token), was in before.items():
        assert call(listener, "GET", path, token=token).json() == was


def test_liking_another_upload_lets_the_first_one_come_back_too(client):
    say(client, "dislike", A)
    say(client, "like", {**A, "video_id": "OtherUpload"})
    unwanted = Store().unwanted()
    assert not unwanted(A) and not unwanted({**A, "video_id": "OtherUpload"})
    say(client, "dislike", {**A, "video_id": "OtherUpload"})
    assert Store().unwanted()(A)


def test_a_song_liked_while_recommendations_are_put_together_is_no_error(client, monkeypatch):
    say(client, "dislike", A)
    real, liked = Store.titles, []

    def titles(self, ids):  # asked between the two looks at what this person thinks of songs
        if not liked:
            liked.append(B)
            Store().add_event({**B, "artists": A["artists"]}, "like")
        return real(self, ids)
    monkeypatch.setattr(Store, "titles", titles)
    r = call(client, "GET", "/api/radio/ccccccccccc")
    assert r.status_code == 200, r.text
    assert liked, "the like came in between"

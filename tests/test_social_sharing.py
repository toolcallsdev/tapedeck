"""Sharing a playlist with people on this server: by link, by name, and editing it together."""
import json

import pytest
from social_kit import World, song

from tapedeck.social import sharing
from tapedeck.store import Store

A, B, C = song("a"), song("b"), song("c")


@pytest.fixture
def world(deck_env):
    return World()


@pytest.fixture
def mix(world):
    """Sara's playlist with A and B."""
    pid = world.sara.ok("POST", "/api/my/playlists", {"name": "Road trip"})["id"]
    for i, s in enumerate((A, B)):
        world.sara.ok("POST", f"/api/playlists/{pid}/items", {"track": s, "slot": i})
    return pid


def titles(person, pid):
    return [i["track"]["title"] for i in person.ok("GET", f"/api/my/playlists/{pid}")["items"]]


def link(person, pid, role="viewer"):
    got = person.ok("POST", f"/api/social/playlists/{pid}/share", {"role": role})
    return got["invite" if role == "editor" else "link"]


def test_a_link_opens_plays_and_saves_a_copy(world, mix):
    code = link(world.sara, mix)["code"]
    assert link(world.sara, mix) == {"code": code, "path": f"/#/shared/{code}"}, "asking again gives the same link"
    got = world.omar.ok("GET", f"/api/social/shared/{code}")
    assert (got["name"], got["by"]["name"], got["count"], got["role"]) == ("Road trip", "Sara", 2, "viewer")
    assert [t["title"] for t in got["tracks"]] == ["Song A", "Song B"]
    assert (got["mine"], got["joined"], got["source"]) == (False, False, "server")
    assert world.sara.ok("GET", f"/api/social/shared/{code}")["mine"] is True
    copy = world.omar.ok("POST", f"/api/social/shared/{code}/copy")
    assert copy["name"] == "Road trip" and copy["id"] != mix
    world.sara.ok("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 9})
    assert titles(world.omar, copy["id"]) == ["Song A", "Song B"], "a copy is yours: later changes don't reach it"


def test_opening_a_link_alone_gives_no_access_by_id(world, mix):
    code = link(world.sara, mix)["code"]
    world.omar.ok("GET", f"/api/social/shared/{code}")
    assert world.omar.refused("GET", f"/api/my/playlists/{mix}")[0] == 404
    assert world.omar.refused("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 1})[0] == 404


def test_keeping_a_shared_playlist_follows_its_changes(world, mix):
    code = link(world.sara, mix)["code"]
    assert world.omar.ok("POST", f"/api/social/shared/{code}/join") == {"playlist_id": mix, "role": "viewer"}
    world.sara.ok("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 9})
    assert titles(world.omar, mix) == ["Song A", "Song B", "Song C"]
    page = world.omar.ok("GET", f"/api/my/playlists/{mix}")
    assert (page["role"], page["by"]["name"], page["shared"]) == ("viewer", "Sara", True)
    [row] = world.omar.ok("GET", "/api/social/playlists")["with_me"]
    assert (row["id"], row["name"], row["count"], row["by"]["name"], row["role"]) == (mix, "Road trip", 3, "Sara", "viewer")
    assert row["covers"] == [A["cover"], B["cover"], C["cover"]]
    assert world.omar.refused("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 1})[0] == 403
    world.omar.ok("DELETE", f"/api/social/playlists/{mix}/membership")
    assert world.omar.ok("GET", "/api/social/playlists") == {"with_me": []}
    assert titles(world.sara, mix) == ["Song A", "Song B", "Song C"]


def test_editing_together_and_who_added_what(world, mix):
    code = link(world.sara, mix, "editor")["code"]
    world.omar.ok("POST", f"/api/social/shared/{code}/join")
    item = world.omar.ok("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 0.5})["id"]
    items = world.sara.ok("GET", f"/api/my/playlists/{mix}")["items"]
    assert [(i["track"]["title"], (i["added_by"] or {}).get("name")) for i in items] == \
        [("Song A", None), ("Song C", "Omar"), ("Song B", None)]
    world.omar.ok("PUT", f"/api/playlists/{mix}/items/{item}", {"slot": 5})
    assert titles(world.sara, mix) == ["Song A", "Song B", "Song C"]
    world.omar.ok("DELETE", f"/api/playlists/{mix}/items/{items[0]['id']}")
    assert titles(world.sara, mix) == ["Song B", "Song C"]
    assert world.omar.refused("PUT", f"/api/my/playlists/{mix}", {"name": "Mine now"})[0] == 404
    assert world.omar.refused("DELETE", f"/api/my/playlists/{mix}")[0] == 404
    assert world.omar.refused("POST", f"/api/social/playlists/{mix}/share", {"role": "viewer"})[0] == 404


def test_an_edit_invite_lasts_seven_days_and_the_people_in_stay(world, mix):
    invite = link(world.sara, mix, "editor")
    assert invite["expires"] == world.clock.at + 7 * 86400
    world.omar.ok("POST", f"/api/social/shared/{invite['code']}/join")
    world.clock.tick(7 * 86400 + 1)
    assert world.owner.refused("GET", f"/api/social/shared/{invite['code']}") == (404, "This playlist is no longer shared")
    assert world.sara.ok("GET", f"/api/social/playlists/{mix}/share")["invite"] is None
    assert link(world.sara, mix, "editor")["code"] != invite["code"]
    world.omar.ok("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 9})


def test_an_invite_copied_again_works_for_seven_days_from_then(world, mix):
    first = link(world.sara, mix, "editor")
    world.clock.tick(6 * 86400)
    again = link(world.sara, mix, "editor")  # for another friend, who opens it two days later
    assert again["code"] == first["code"], "the one sent to the first friend stays good"
    world.clock.tick(2 * 86400)
    assert world.omar.ok("POST", f"/api/social/shared/{again['code']}/join")["role"] == "editor"


def test_sharing_with_a_person_changing_their_role_and_removing_them(world, mix):
    path = f"/api/social/playlists/{mix}/people/omar"
    got = world.sara.ok("PUT", path, {"role": "editor"})
    assert [(p["id"], p["name"], p["role"]) for p in got["people"]] == [("omar", "Omar", "editor")]
    assert world.omar.ok("GET", "/api/social/playlists")["with_me"][0]["role"] == "editor"
    world.sara.ok("PUT", path, {"role": "viewer"})
    assert world.omar.refused("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 1})[0] == 403
    assert world.sara.ok("DELETE", path)["people"] == []
    assert world.omar.refused("GET", f"/api/my/playlists/{mix}")[0] == 404
    for who in ("nobody", "sara"):
        assert world.sara.refused("PUT", f"/api/social/playlists/{mix}/people/{who}", {"role": "viewer"})[0] == 404
    assert world.sara.refused("PUT", path, {"role": "boss"})[0] == 400


@pytest.mark.parametrize("off", [False, True])
def test_an_invite_sent_before_does_not_give_editing_back(world, mix, off):
    code, play = link(world.sara, mix, "editor")["code"], link(world.sara, mix)["code"]
    for friend in (world.omar, world.owner):
        friend.ok("POST", f"/api/social/shared/{code}/join")
    path = f"/api/social/playlists/{mix}/people/omar"
    got = world.sara.ok("DELETE", path) if off else world.sara.ok("PUT", path, {"role": "viewer"})
    assert world.omar("POST", f"/api/social/shared/{code}/join").status_code == 404
    assert got["invite"] is None and got["link"]["code"] == play, "the link to play stays"
    assert world.omar.ok("POST", f"/api/social/shared/{play}/join")["role"] == "viewer"
    assert world.omar.refused("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 1})[0] == 403
    world.owner.ok("POST", f"/api/playlists/{mix}/items", {"track": C, "slot": 9})  # the others go on editing
    again = link(world.sara, mix, "editor")["code"]
    assert again != code
    world.sara.ok("PUT", path, {"role": "viewer"})
    assert link(world.sara, mix, "editor")["code"] == again, "nothing was taken away: the invite stays"
    assert world.omar.ok("POST", f"/api/social/shared/{again}/join")["role"] == "editor", "a new invite is the owner's word"


def test_stop_sharing_ends_everything_but_saved_copies(world, mix):
    code = link(world.sara, mix)["code"]
    edit = link(world.sara, mix, "editor")["code"]
    world.omar.ok("POST", f"/api/social/shared/{edit}/join")
    copy = world.omar.ok("POST", f"/api/social/shared/{code}/copy")["id"]
    got = world.sara.ok("DELETE", f"/api/social/playlists/{mix}/share")
    assert (got["link"], got["invite"], got["people"]) == (None, None, [])
    for dead in (code, edit, "nonsense"):
        assert world.omar.refused("GET", f"/api/social/shared/{dead}") == (404, "This playlist is no longer shared")
    assert world.omar.refused("GET", f"/api/my/playlists/{mix}")[0] == 404
    assert titles(world.omar, copy) == ["Song A", "Song B"]
    assert world.sara.ok("GET", f"/api/my/playlists/{mix}")["shared"] is False


def test_deleting_the_playlist_or_the_owner_ends_the_share(world, mix):
    code = link(world.sara, mix)["code"]
    world.omar.ok("POST", f"/api/social/shared/{code}/join")
    world.sara.ok("DELETE", f"/api/my/playlists/{mix}")
    assert world.omar.refused("GET", f"/api/social/shared/{code}")[0] == 404
    assert world.omar.ok("GET", "/api/social/playlists")["with_me"] == []
    pid = world.sara.ok("POST", "/api/my/playlists", {"name": "Two"})["id"]
    code = link(world.sara, pid)["code"]
    world.omar.ok("POST", f"/api/social/shared/{code}/join")
    Store().remove_account("sara")
    assert world.omar.refused("GET", f"/api/social/shared/{code}")[0] == 404
    assert world.omar.ok("GET", "/api/social/playlists")["with_me"] == []


def test_songs_hidden_by_a_privacy_rule_are_left_out_and_counted(world):
    pid = world.owner.ok("POST", "/api/my/playlists", {"name": "Mine"})["id"]
    for i, s in enumerate((A, B)):
        world.owner.ok("POST", f"/api/playlists/{pid}/items", {"track": s, "slot": i})
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Artist A", "label": "Artist A"})
    code = link(world.owner, pid)["code"]
    assert world.owner.ok("GET", f"/api/social/playlists/{pid}/share")["left_out"] == 1
    assert titles(world.owner, pid) == ["Song A", "Song B"], "the owner still sees their own list"
    got = world.sara.ok("GET", f"/api/social/shared/{code}")
    assert (got["count"], [t["title"] for t in got["tracks"]]) == (1, ["Song B"])
    world.sara.ok("POST", f"/api/social/shared/{code}/join")
    assert titles(world.sara, pid) == ["Song B"]
    [row] = world.sara.ok("GET", "/api/social/playlists")["with_me"]
    assert (row["count"], row["covers"]) == (1, [B["cover"]]), "not even the cover gives it away"
    copy = world.sara.ok("POST", f"/api/social/playlists/{pid}/copy")
    assert titles(world.sara, copy["id"]) == ["Song B"]


def test_an_editor_cannot_find_or_move_a_song_the_owner_hides(world):
    pid = world.owner.ok("POST", "/api/my/playlists", {"name": "Mine"})["id"]
    hidden, shown = (world.owner.ok("POST", f"/api/playlists/{pid}/items", {"track": s, "slot": i})["id"] for i, s in enumerate((A, B)))
    world.owner.ok("POST", "/api/private", {"kind": "artist", "key": "Artist A", "label": "Artist A"})
    world.owner.ok("PUT", f"/api/social/playlists/{pid}/people/sara", {"role": "editor"})
    for item, code in ((hidden, 404), (shown, 200)):
        assert world.sara("PUT", f"/api/playlists/{pid}/items/{item}", {"slot": 5}).status_code == code
        assert world.sara("DELETE", f"/api/playlists/{pid}/items/{item}").status_code == code
    assert titles(world.owner, pid) == ["Song A"]


def test_a_turned_off_account_takes_its_shared_lists_along(world, mix):
    code = link(world.sara, mix)["code"]
    world.omar.ok("POST", f"/api/social/shared/{code}/join")
    Store().update_person("sara", disabled=True)
    assert world.omar.ok("GET", "/api/social/playlists")["with_me"] == []
    for path in (f"/api/my/playlists/{mix}", f"/api/social/shared/{code}"):
        assert world.omar.refused("GET", path)[0] == 404


def test_a_page_says_shared_only_while_it_is(world, mix, monkeypatch):
    link(world.sara, mix, "editor")
    assert world.sara.ok("GET", f"/api/my/playlists/{mix}")["shared"] is True
    monkeypatch.setattr(sharing.time, "time", lambda: world.clock() + 8 * 86400)
    assert world.sara.ok("GET", f"/api/my/playlists/{mix}")["shared"] is False


def test_where_a_list_came_from_stays_with_its_owner(world):
    """The link it was imported from and the songs that weren't found are the owner's: a missed song can be a hidden one."""
    store = Store(account="sara")
    pid = store.create_playlist("Imported", source="spotify", source_url="https://open.spotify.com/playlist/x?si=mine", state="importing")
    store.add_playlist_item(pid, A, 1)
    store.set_playlist_state(pid, "ready", ["Secret — Hidden Artist"])
    world.omar.ok("POST", f"/api/social/shared/{link(world.sara, pid)['code']}/join")
    theirs, own = (p.ok("GET", f"/api/my/playlists/{pid}") for p in (world.omar, world.sara))
    assert (theirs["source_url"], theirs["missed"]) == (None, [])
    assert own["source_url"].endswith("si=mine") and own["missed"] == ["Secret — Hidden Artist"]


def test_only_the_owner_is_told_that_an_import_stopped(world):
    """The apps offer a Retry with it, which needs the link only the owner gets."""
    store = Store(account="sara")
    pid = store.create_playlist("Imported", source="spotify", source_url="https://open.spotify.com/playlist/x", state="importing")
    world.omar.ok("POST", f"/api/social/shared/{link(world.sara, pid)['code']}/join")
    states = []
    for state in ("importing", "failed"):
        store.set_playlist_state(pid, state)
        states.append([p.ok("GET", f"/api/my/playlists/{pid}")["state"] for p in (world.omar, world.sara)])
    assert states == [["importing", "importing"], ["ready", "failed"]]


def test_a_viewer_code_never_takes_editing_away(world, mix):
    world.omar.ok("POST", f"/api/social/shared/{link(world.sara, mix, 'editor')['code']}/join")
    assert world.omar.ok("POST", f"/api/social/shared/{link(world.sara, mix)['code']}/join")["role"] == "editor"
    assert world.sara.refused("POST", f"/api/social/shared/{link(world.sara, mix)['code']}/join")[0] == 409


def test_an_edit_invite_is_still_to_be_joined_by_someone_who_only_listens(world, mix):
    play, edit = link(world.sara, mix)["code"], link(world.sara, mix, "editor")["code"]

    def joined(code):  # true: the page of that link offers no Join
        return world.omar.ok("GET", f"/api/social/shared/{code}")["joined"]

    world.omar.ok("POST", f"/api/social/shared/{play}/join")
    assert (joined(play), joined(edit)) == (True, False)
    world.omar.ok("POST", f"/api/social/shared/{edit}/join")
    assert (joined(play), joined(edit)) == (True, True)


def test_only_your_own_tapedeck_playlists_and_never_an_agent(world, mix):
    assert world.omar.refused("GET", f"/api/social/playlists/{mix}/share")[0] == 404
    assert world.sara.refused("POST", "/api/social/playlists/navidrome1/share", {"role": "viewer"})[0] == 404
    code = link(world.sara, mix)["code"]
    for method, path in (("GET", f"/api/social/shared/{code}"), ("POST", f"/api/social/shared/{code}/copy"),
                         ("GET", "/api/social/playlists"), ("GET", f"/api/social/playlists/{mix}/share")):
        assert world.agent.refused(method, path)[0] == 403


def test_a_song_cannot_carry_a_cover_that_is_not_a_web_picture(deck_env):
    """The apps draw covers of playlists others share. Anything but an https picture is dropped when it comes in, so
    none can be read as a path on this server or as another one's address."""
    w = World()
    pid = w.sara.ok("POST", "/api/my/playlists", {"name": "Mix"})["id"]
    for n, bad in enumerate(["/https://evil.example/x.jpg", "//evil.example/x", "http://evil.example/x", "javascript:x", 7]):
        w.sara.ok("POST", f"/api/playlists/{pid}/items", {"track": {**song("cdefg"[n]), "cover": bad}, "slot": n})
    w.sara.ok("POST", f"/api/playlists/{pid}/items", {"track": song("b"), "slot": 9})
    covers = [i["track"].get("cover") for i in w.sara.ok("GET", f"/api/my/playlists/{pid}")["items"]]
    assert covers == [None] * 5 + [song("b")["cover"]]


HALF = "\ud83d"  # half an emoji: a request can carry it as an escape, no answer can


def test_a_song_goes_into_a_playlist_as_every_app_can_read_it(world, mix):
    """Whatever someone invited to edit sends, the owner can still open the list and download their data."""
    world.omar.ok("POST", f"/api/social/shared/{link(world.sara, mix, 'editor')['code']}/join")
    odd = [{"title": f"Hi {HALF}", "artists": [f"Some {HALF}", HALF], "album": f"One {HALF}", "duration": 200.5},
           {"title": "Hi", "cover": f"https://lh3.googleusercontent.com/{HALF}", "artist_ids": [f"UC{HALF}", 7], "duration": "3:20"},
           {"title": "Hi", "album": {"name": "One"}, "album_id": 2 ** 63, "artist_id": 7, "playlist_id": [1], "duration": float("nan")}]
    for n, track in enumerate(odd):
        r = world.client.post(f"/api/playlists/{mix}/items", headers={**world.omar.headers, "Content-Type": "application/json"},
                              content=json.dumps({"track": {**track, "video_id": "cde"[n] * 11}, "slot": 2 + n}))
        assert r.status_code == 201, r.text
    got = [i["track"] for i in world.sara.ok("GET", f"/api/my/playlists/{mix}")["items"]][2:]
    assert [(t["title"], t["artists"], t["album"], t["duration"]) for t in got] == [
        ("Hi", ["Some"], "One", 200), ("Hi", [], None, None), ("Hi", [], None, None)]
    assert (got[1]["cover"], got[1]["artist_ids"]) == ("https://lh3.googleusercontent.com/", ["UC", None])
    assert [got[2][k] for k in ("album_id", "artist_id", "playlist_id")] == [None] * 3
    assert len(world.sara.ok("GET", "/api/export")["playlists"][0]["items"]) == 5


def test_a_songs_title_keeps_its_words_apart_and_is_never_empty(world, mix):
    path = f"/api/playlists/{mix}/items"
    world.sara.ok("POST", path, {"track": {**song("c"), "title": "Side\tA\nLive"}, "slot": 9})
    assert world.sara.ok("GET", f"/api/my/playlists/{mix}")["items"][-1]["track"]["title"] == "Side A Live"
    assert world.sara.refused("POST", path, {"track": {**song("d"), "title": " \t "}, "slot": 9})[0] == 400

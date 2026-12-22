"""Writes a database the way the first version of encrypted history did (commit 8a11bfc, 13 December 2026), which one
live server runs. Run by test_encrypted_old_format.py in a process of its own, with that commit's files on the path:

    PYTHONPATH=<folder with that commit's src> python tests/old_encrypted_db.py <data folder>

tests/data/encrypted-2026-12-13.sql is one such database, dumped, for clones that don't have the commit.
"""
import calendar
import os
import sys

SONG = {"video_id": "Secr3tVid0A", "title": "Midnight Confession", "artists": ["Hidden Artist", "Second Voice"],
        "artist_id": "UCsecretartist000000001", "album": "Private Album", "album_id": "MPREsecretalbumA",
        "cover": "https://lh3.googleusercontent.com/secret-cover-a", "duration": 210}
OTHER = {"video_id": "Qu1etTrackB", "title": "Another Quiet Track", "artists": ["Quiet Person"], "duration": 180}


def main(data: str) -> None:
    os.environ["TAPEDECK_DATA"] = data
    from tapedeck.exports import Play
    from tapedeck.store import Store

    def at(day: int, hour: int) -> float:
        return float(calendar.timegm((2026, 11, day, hour, 0, 0)))
    admin = Store()
    admin.add_account("sara")
    admin.set_login("sara", "sara", "correct-horse-battery")
    # brought over from Spotify before encrypting: the first version left these readable
    Store(account="sara").add_outside_plays("spotify", [Play(at(1, 9), "Export Only Song", "Export Only Singer", None, 200_000, None)])
    Store(account="sara").add_event(SONG, "play", ts=at(2, 20))
    admin.xmatch_put("song:exportonlysong|exportonlysinger", {**OTHER, "title": "Export Only Song"})
    admin.enable_history_encryption("sara", "correct-horse-battery")
    account, dek = admin.check_login_with_dek("sara", "correct-horse-battery")
    print(admin.new_session(account, dek=dek))  # a device that was signed in when the server was updated
    sara = Store(account="sara", dek=dek)
    for track, event, day, hour in ((SONG, "finish", 2, 21), (SONG, "like", 2, 22), (OTHER, "play", 3, 8), (OTHER, "skip", 3, 9)):
        sara.add_event(track, event, ts=at(day, hour))
    code = "ABCDEFGHJKLM"
    admin.new_pair_code("sara", code, 4_000_000_000.0, dek=dek)
    print(code)


if __name__ == "__main__":
    main(sys.argv[1])

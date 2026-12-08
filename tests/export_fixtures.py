"""Small account exports built from the documented formats (sources in .planning/2026-12-08-bulk-import.md).

Every name and value is invented; only the file names and field names are real. Used by the tests and, through
`python tests/export_fixtures.py <dir>`, to make the files for a live run.
"""
import io
import json
import sys
import zipfile
from pathlib import Path


def spotify_files() -> dict[str, bytes]:
    playlists = {"playlists": [
        {"name": "Road Trip", "lastModifiedDate": "2025-06-01", "collaborators": [], "description": "",
         "numberOfFollowers": 0, "items": [
             {"track": {"trackName": "Panama", "artistName": "Van Halen", "albumName": "1984",
                        "trackUri": "spotify:track:0abcdefghijklmnopqrstu"}, "episode": None, "localTrack": None,
              "audiobook": None, "addedDate": "2025-06-01"},
             {"track": None, "episode": {"episodeName": "Ep 1", "showName": "Some Show",
                                         "episodeUri": "spotify:episode:1xyz"}, "localTrack": None,
              "audiobook": None, "addedDate": "2025-06-02"},
             {"track": None, "episode": None, "localTrack": {"uri": "spotify:local:A:B:C:240"}, "audiobook": None,
              "addedDate": "2025-06-03"},
             {"track": {"trackName": "Nowhere Song", "artistName": "Nobody Band", "albumName": "Lost",
                        "trackUri": "spotify:track:1abcdefghijklmnopqrstu"}, "addedDate": "2025-06-04"},
         ]},
        {"name": "Focus", "lastModifiedDate": "2025-07-01", "collaborators": [], "description": None,
         "numberOfFollowers": 3, "items": [
             {"track": {"trackName": "Get Lucky", "artistName": "Daft Punk", "albumName": "Random Access Memories",
                        "trackUri": "spotify:track:2abcdefghijklmnopqrstu"}, "addedDate": "2025-07-01"},
         ]},
    ]}
    library = {"tracks": [{"artist": "Daft Punk", "album": "Random Access Memories", "track": "Get Lucky",
                           "uri": "spotify:track:2abcdefghijklmnopqrstu"},
                          {"artist": "Van Halen", "album": "1984", "track": "Jump",
                           "uri": "spotify:track:3abcdefghijklmnopqrstu"}],
               "albums": [{"artist": "Daft Punk", "album": "Discovery", "uri": "spotify:album:2noRn2Aes5aoNVsU6iWThc"}],
               "artists": [{"name": "Fleetwood Mac", "uri": "spotify:artist:08GQAI4eElDnROBrJRGE0X"}],
               "shows": [], "episodes": [], "bannedTracks": [], "bannedArtists": [], "other": []}
    return {"Spotify Account Data/Playlist1.json": json.dumps(playlists).encode(),
            "Spotify Account Data/YourLibrary.json": json.dumps(library).encode(),
            "Spotify Account Data/StreamingHistory_music_0.json": b"[]",
            "Spotify Account Data/Userdata.json": b'{"username": "someone"}'}


def _zip(files: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in files.items():
            z.writestr(name, data)
    return buf.getvalue()


def spotify_zip() -> bytes:
    return _zip(spotify_files())


def apple_zip() -> bytes:
    """Apple Media Services information.zip → Apple_Media_Services.zip → Apple Music Activity/ (newer exports zip the
    tracks file once more: Apple Music Library Tracks.json.zip)."""
    tracks = [
        {"Content Type": "song", "Track Identifier": 182872850, "Title": "Panama", "Artist": "Van Halen",
         "Album": "1984", "Track Like Rating": "liked", "Favorite Status - Track": True},
        {"Content Type": "song", "Track Identifier": 182873138, "Title": "Dreams", "Artist": "Fleetwood Mac",
         "Album": "Rumours", "Track Like Rating": "none", "Favorite Status - Track": False},
    ]
    lists = [
        {"Container Type": "Playlist", "Container Identifier": 3001, "Title": "Gym",
         "Playlist Item Identifiers": [182872850, 182873138, 999999999]},
        {"Container Type": "Folder", "Container Identifier": 3002, "Title": "Old stuff"},
    ]
    favs = ("Favorite Type,Item Reference,Item Description,Last Modified,Preference\n"
            "Song,182873138,Fleetwood Mac - Dreams,2025-01-02T10:00:00Z,LIKE\n"
            "Song,555,Somebody - Disliked Tune,2025-01-02T10:00:00Z,DISLIKE\n"
            "Artist,777,Daft Punk,2025-01-03T10:00:00Z,LIKE\n")
    inner = _zip({
        "Apple Music Activity/Apple Music Library Tracks.json.zip":
            _zip({"Apple Music Library Tracks.json": json.dumps(tracks).encode()}),
        "Apple Music Activity/Apple Music Library Playlists.json": json.dumps(lists).encode(),
        "Apple Music Activity/Apple Music - Favorites.csv": favs.encode(),
        "Apple Music Activity/Apple Music Play Activity.csv": b"Song Name,Artist Name\nx,y\n",
    })
    return _zip({"Apple Media Services information/Apple_Media_Services.zip": inner})


def library_xml() -> bytes:
    import plistlib
    return plistlib.dumps({
        "Major Version": 1, "Minor Version": 1, "Application Version": "1.5",
        "Tracks": {
            "101": {"Track ID": 101, "Name": "Panama", "Artist": "Van Halen", "Album": "1984", "Loved": True},
            "102": {"Track ID": 102, "Name": "Dreams", "Artist": "Fleetwood Mac", "Album": "Rumours"},
            "103": {"Track ID": 103, "Name": "A Podcast", "Artist": "Host", "Podcast": True},
        },
        "Playlists": [
            {"Name": "Library", "Master": True, "Playlist ID": 1, "Playlist Items": [{"Track ID": 101}]},
            {"Name": "Music", "Distinguished Kind": 4, "Playlist ID": 2, "Playlist Items": [{"Track ID": 101}]},
            {"Name": "Recently Added", "Smart Info": b"x", "Playlist ID": 3, "Playlist Items": [{"Track ID": 102}]},
            {"Name": "Evening", "Playlist ID": 4, "Playlist Persistent ID": "ABC123",
             "Playlist Items": [{"Track ID": 102}, {"Track ID": 101}, {"Track ID": 103}]},
        ],
    })


def takeout_files() -> dict[str, bytes]:
    base = "Takeout/YouTube and YouTube Music/"
    return {
        base + "playlists/playlists.csv":
            b"Playlist ID,Add new videos to top,Playlist Title (Original),Playlist Visibility\nPLx,False,Gym,Private\n",
        base + "playlists/Gym-videos.csv":
            b"Video ID,Playlist Video Creation Timestamp\naaaaaaaaaaa,2024-04-24T09:05:28+00:00\n"
            b" -bbbbbbbbbb,2024-04-24T09:06:28+00:00\n",
        # An older export: a playlist block, a blank line, then the videos.
        base + "playlists/Old mix.csv":
            b"Playlist Id,Channel Id,Time Created,Time Updated,Title,Description,Visibility\n"
            b"PLold,UCme,2022-01-01,2022-01-02,Old mix,,Private\n\nVideo Id,Time Added\nccccccccccc,2022-01-01\n",
        base + "playlists/Watch later-videos.csv": b"Video ID,Playlist Video Creation Timestamp\nddddddddddd,2024\n",
        base + "music (library and uploads)/music library songs.csv":
            b"Video ID,Song Title,Album Title,Artist Name 1,Artist Name 2\n"
            b"aaaaaaaaaaa,Takeout Song,Some Album,Singer,Guest\n",
        base + "subscriptions/subscriptions.csv":
            b"Channel Id,Channel Url,Channel Title\nUCartist00000000000000001,http://www.youtube.com/channel/"
            b"UCartist00000000000000001,The Artist\nUCvlogger0000000000000001,http://x,A Vlogger\n",
        base + "history/watch-history.json": b"[]",
    }


def takeout_zip() -> bytes:
    return _zip(takeout_files())


if __name__ == "__main__":
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    (out / "my_spotify_data.zip").write_bytes(spotify_zip())
    (out / "Apple Media Services information.zip").write_bytes(apple_zip())
    (out / "Library.xml").write_bytes(library_xml())
    (out / "takeout-20261208.zip").write_bytes(takeout_zip())
    for name, data in takeout_files().items():  # the same Takeout, unpacked, for the folder path
        p = out / "Takeout folder" / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
    print(f"wrote fixtures to {out}")

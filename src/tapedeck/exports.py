"""Read the account export a person downloads from Spotify, Apple or Google into playlists, liked songs and artists.

An export arrives as the zip the service sends (zips inside it are opened too), as the folder it unpacks to, or as
the few files a browser picked out of that folder. Only the library files described above each reader are read;
everything else in the export (play history, account details, videos) is never opened.

Where each format comes from is recorded in `.planning/2026-12-08-bulk-import.md`.
"""
import csv
import functools
import io
import json
import plistlib
import re
import tempfile
import zipfile
from collections.abc import Callable
from contextlib import ExitStack
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath
from typing import Self
from xml.parsers.expat import ExpatError

from .models import Track

MAX_FILE = 100 * 1024 * 1024    # one file inside an export; a library file is tens of MB even for 20,000 songs
MAX_TOTAL = 512 * 1024 * 1024   # everything read from one export, so a zip bomb can't fill memory
MAX_ENTRIES = 200_000           # files listed across the export and the zips inside it
MAX_DEPTH = 2                   # zips inside zips: Apple's export goes outer → Apple_Media_Services → Tracks.json.zip
MAX_NESTED = 20                 # zips inside zips opened per export (Apple's: 2, or a few "Part N of M")
NESTED_MAX = 2 * 1024 ** 3      # every zip inside a zip of one export together, copied out once to temporary files
READ_SUFFIXES = (".json", ".csv", ".xml", ".txt")


@dataclass
class Playlist:
    key: str          # stable id within the service, so importing the same export again reuses the playlist
    name: str
    songs: list[Track] = field(default_factory=list)


@dataclass
class Library:
    service: str      # "spotify" | "apple" | "youtube"
    playlists: list[Playlist] = field(default_factory=list)
    likes: list[Track] = field(default_factory=list)
    artists: list[dict] = field(default_factory=list)   # {"name", "artist_id"?}


class Export:
    """The readable files of one export, by path inside it ("/"-separated)."""

    def __init__(self, files: dict[str, Callable[[], bytes]], stack: ExitStack | None = None):
        self.files = files
        self.total = 0
        self._stack = stack or ExitStack()  # the zips and temporary files the readers above keep open

    def close(self) -> None:
        self._stack.close()

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *exc) -> None:
        self.close()

    @classmethod
    def from_files(cls, files: dict[str, bytes], zips: dict[str, bytes] | None = None) -> "Export":
        """Files picked out of an unpacked export folder; `zips` are zips inside it (Apple's Tracks.json.zip)."""
        out = {_clean(p): (lambda b=b: b) for p, b in files.items() if _clean(p)}
        walk = _Walk()
        for p, b in (zips or {}).items():
            try:
                out.update(_zip_files(walk.stack.enter_context(zipfile.ZipFile(io.BytesIO(b))), _clean(p) + "/", 1, walk))
            except zipfile.BadZipFile:
                continue
        return cls(out, walk.stack)

    @classmethod
    def from_path(cls, path: Path) -> "Export":
        path = Path(path)
        walk = _Walk()
        if path.is_dir():
            out = {}
            for f in sorted(path.rglob("*")):
                rel = f.relative_to(path).as_posix()
                if f.is_file() and f.suffix.lower() == ".zip":
                    out.update(_zip_files(walk.stack.enter_context(zipfile.ZipFile(f)), rel + "/", 0, walk))
                elif f.is_file() and f.suffix.lower() in READ_SUFFIXES:
                    out[rel] = (lambda f=f: _read_capped(f.open("rb")))
                if len(out) > MAX_ENTRIES:
                    raise ValueError("That folder has too many files to be a music export")
            return cls(out, walk.stack)
        if zipfile.is_zipfile(path):
            return cls(_zip_files(walk.stack.enter_context(zipfile.ZipFile(path)), "", 0, walk), walk.stack)
        if path.suffix.lower() in READ_SUFFIXES:  # a single Library.xml or playlist file
            return cls({path.name: lambda: _read_capped(path.open("rb"))})
        raise ValueError("Choose the zip file or folder your music service sent you")

    def names(self) -> list[str]:
        return list(self.files)

    def read(self, name: str) -> bytes:
        data = self.files[name]()
        self.total += len(data)
        if self.total > MAX_TOTAL:
            raise ValueError("That export is too large to be a music library")
        return data

    def text(self, name: str) -> str:
        raw = self.read(name)
        if raw[:2] in (b"\xff\xfe", b"\xfe\xff"):
            return raw.decode("utf-16")
        return raw.decode("utf-8-sig", errors="replace")

    def json(self, name: str):
        try:
            return json.loads(self.text(name))
        except json.JSONDecodeError as e:
            raise ValueError(f"{PurePosixPath(name).name} in the export isn't readable JSON") from e

    def rows(self, name: str) -> list[dict]:
        return list(csv.DictReader(io.StringIO(self.text(name))))

    def find(self, *basenames: str, under: str = "") -> list[str]:
        """Files with one of these names (any case), optionally inside a folder whose path contains `under`."""
        want = {b.casefold() for b in basenames}
        return sorted(n for n in self.files
                      if PurePosixPath(n).name.casefold() in want and under.casefold() in n.casefold())


def _clean(p: str) -> str:
    parts = [x for x in str(p).replace("\\", "/").split("/") if x not in ("", ".", "..")]
    return "/".join(parts)


def _read_capped(f) -> bytes:
    """Read at most MAX_FILE bytes. A zip entry's declared size can lie, so the cap is on what is actually read."""
    with f:
        data = f.read(MAX_FILE + 1)
    if len(data) > MAX_FILE:
        raise ValueError("A file in that export is too large to be a music library")
    return data


class _Walk:
    """One export's walk through its zips: what it keeps open, and the counts the limits apply to."""

    def __init__(self):
        self.stack = ExitStack()
        # memory up to 32 MB, then disk; every one is entered on `stack`, which closes it
        self.temp = functools.partial(tempfile.SpooledTemporaryFile, max_size=32 * 1024 * 1024)
        self.entries = 0
        self.nested = 0
        self.spooled = 0

    def spool(self, z: zipfile.ZipFile, info: zipfile.ZipInfo):
        """Copy a zip inside a zip out once (memory up to 32 MB, then a temporary file), so reading its files
        doesn't decompress the outer entry again on every seek. Stops once this export's copies pass NESTED_MAX,
        whatever the entries claim."""
        f = self.stack.enter_context(self.temp())
        with z.open(info) as src:
            while chunk := src.read(1024 * 1024):
                self.spooled += len(chunk)
                if self.spooled > NESTED_MAX:
                    raise ValueError("A zip inside that export is too large")
                f.write(chunk)
        f.seek(0)
        return f


def _zip_files(z: zipfile.ZipFile, prefix: str, depth: int, walk: _Walk) -> dict[str, Callable[[], bytes]]:
    out: dict[str, Callable[[], bytes]] = {}
    for info in z.infolist():
        walk.entries += 1
        if walk.entries > MAX_ENTRIES:
            raise ValueError("That zip has too many files to be a music export")
        if info.is_dir():
            continue
        name = _clean(prefix + info.filename)
        low = name.lower()
        if low.endswith(".zip"):  # Apple's export is a zip of zips
            if depth >= MAX_DEPTH or walk.spooled + info.file_size > NESTED_MAX:
                continue
            walk.nested += 1
            if walk.nested > MAX_NESTED:
                raise ValueError("That zip has too many zips inside it to be a music export")
            try:
                inner = walk.stack.enter_context(zipfile.ZipFile(walk.spool(z, info)))
            except zipfile.BadZipFile:
                continue
            out.update(_zip_files(inner, name + "/", depth + 1, walk))
        elif low.endswith(READ_SUFFIXES) and not PurePosixPath(name).name.startswith("._"):
            out[name] = (lambda info=info, z=z: _read_capped(z.open(info)))
    return out


def read(export: Export) -> Library:
    """Whichever service this export is from, as a Library. Raises ValueError for anything else."""
    csv.field_size_limit(MAX_FILE)  # a long field (a playlist description) is fine; the default stops at 128 KB
    for detect in (_spotify, _apple_privacy, _apple_xml, _takeout):
        try:
            lib = detect(export)
        except (zipfile.BadZipFile, csv.Error, UnicodeError, EOFError) as e:  # a damaged or odd file: say so, no 500
            raise ValueError(f"Part of that export is damaged or unreadable ({type(e).__name__}). "
                             "Download it again and retry.") from e
        if lib is not None:
            return lib
    raise ValueError("Tapedeck can't find a Spotify, Apple Music or YouTube Music library in that export")


def _track(title, artist, album=None, **extra) -> Track | None:
    title = (title or "").strip()
    artist = (artist or "").strip()
    if not title:
        return None
    return Track(title=title, artists=[artist] if artist else [], album=(album or "").strip() or None, **extra)


def _dedupe(tracks: list[Track]) -> list[Track]:
    seen, out = set(), []
    for t in tracks:
        k = t.video_id or t.spotify_id or (t.title.casefold(), t.artist.casefold())
        if k not in seen:
            seen.add(k)
            out.append(t)
    return out


# ---- Spotify: "Account data" from spotify.com/account/privacy ----------------------------------------------------
# Spotify Account Data/Playlist1.json (Playlist2.json, ...): {"playlists": [{name, items: [{track: {trackName,
# artistName, albumName, trackUri} | episode | localTrack}]}]}. YourLibrary.json: tracks [{artist, album, track,
# uri}] are Liked Songs, artists [{name, uri}] are followed artists.
_SPOTIFY_PLAYLIST = re.compile(r"^playlist\d*\.json$", re.IGNORECASE)


def _spotify_id(uri) -> str | None:
    m = re.fullmatch(r"spotify:track:([A-Za-z0-9]{22})", str(uri or "").strip())
    return m.group(1) if m else None


def _spotify(export: Export) -> Library | None:
    lists = [n for n in export.names() if _SPOTIFY_PLAYLIST.match(PurePosixPath(n).name)]
    library = export.find("YourLibrary.json")
    if not lists and not library:
        return None
    lib = Library("spotify")
    seen_keys: dict[str, int] = {}
    for name in lists:
        data = export.json(name)
        for p in (data.get("playlists") if isinstance(data, dict) else None) or []:
            if not isinstance(p, dict):
                continue
            songs = []
            for item in p.get("items") or []:
                t = item.get("track") if isinstance(item, dict) else None
                if not isinstance(t, dict):  # a podcast episode, an audiobook or a file from the phone
                    continue
                tr = _track(t.get("trackName"), t.get("artistName"), _str(t.get("albumName")),
                            spotify_id=_spotify_id(t.get("trackUri")))
                if tr:
                    songs.append(tr)
            title = _str(p.get("name")) or "Spotify playlist"
            key = str(p.get("uri") or title)
            seen_keys[key] = seen_keys.get(key, 0) + 1  # two playlists with the same name stay two playlists
            if seen_keys[key] > 1:
                key = f"{key}#{seen_keys[key]}"
            lib.playlists.append(Playlist(key, title, songs))
    for name in library:
        data = export.json(name)
        if not isinstance(data, dict):
            continue
        for t in data.get("tracks") or []:
            tr = isinstance(t, dict) and _track(t.get("track"), t.get("artist"), _str(t.get("album")),
                                                spotify_id=_spotify_id(t.get("uri")))
            if tr:
                lib.likes.append(tr)
        for a in data.get("artists") or []:
            if isinstance(a, dict) and _str(a.get("name")):
                lib.artists.append({"name": _str(a["name"])})
    return _finish(lib)


# ---- Apple: privacy.apple.com "Apple Media Services information" ------------------------------------------------
# Apple Music Activity/Apple Music Library Tracks.json (or .json.zip): [{Track Identifier, Title, Artist, Album,
# Favorite Status - Track, Track Like Rating}]. Apple Music Library Playlists.json: [{Container Type, Title,
# Container Identifier, Playlist Item Identifiers: [Track Identifier]}]. Apple Music - Favorites.csv: Favorite Type,
# Item Reference, Item Description ("Artist - Title" for a song), Preference (LIKE / DISLIKE).
def _apple_privacy(export: Export) -> Library | None:
    tracks_files = export.find("Apple Music Library Tracks.json")
    lists_files = export.find("Apple Music Library Playlists.json")
    favs_files = export.find("Apple Music - Favorites.csv")
    if not (tracks_files or lists_files or favs_files):
        return None
    lib = Library("apple")
    by_id: dict[str, Track] = {}
    for name in tracks_files:
        for t in _list(export.json(name)):
            tr = _track(t.get("Title"), t.get("Artist"), _str(t.get("Album")))
            if not tr:
                continue
            if t.get("Track Identifier") is not None:
                by_id[str(t["Track Identifier"])] = tr
            if t.get("Favorite Status - Track") is True or str(t.get("Track Like Rating") or "").lower() == "liked":
                lib.likes.append(tr)
    for name in lists_files:
        for p in _list(export.json(name)):
            if p.get("Container Type") not in (None, "Playlist"):  # folders, favourites and subscribed lists
                continue
            ids = p.get("Playlist Item Identifiers") or []
            songs = [by_id[str(i)] for i in ids if str(i) in by_id]  # songs not in your library aren't named
            title = _str(p.get("Title")) or "Apple Music playlist"
            lib.playlists.append(Playlist(str(p.get("Container Identifier") or title), title, songs))
    for name in favs_files:
        for r in export.rows(name):
            kind, pref = (r.get("Favorite Type") or "").strip().lower(), (r.get("Preference") or "").strip().upper()
            desc = (r.get("Item Description") or "").strip()
            if pref != "LIKE" or not desc:
                continue
            if kind == "artist":
                lib.artists.append({"name": desc})
            elif kind == "song":
                tr = by_id.get(str(r.get("Item Reference") or "").strip())
                if not tr and " - " in desc:
                    artist, title = desc.split(" - ", 1)
                    tr = _track(title, artist)
                if tr:
                    lib.likes.append(tr)
    return _finish(lib)


# ---- Apple: the Music app's File > Library > Export Library (Library.xml) and Export Playlist (.txt) -------------
# Library.xml is a property list: Tracks {id: {Track ID, Name, Artist, Album, Loved}}, Playlists [{Name, Playlist
# Persistent ID, Playlist Items [{Track ID}]}], where Master, Distinguished Kind, Smart Info and Folder mark lists
# the app made itself. A text export is tab-separated with a header row (Name, Artist, Album, ...).
def _apple_xml(export: Export) -> Library | None:
    lib = Library("apple")
    found = False
    for name in export.names():
        low = name.lower()
        if low.endswith(".xml"):
            raw = export.read(name)
            if b"<plist" not in raw[:2000]:
                continue
            try:
                data = plistlib.loads(raw)
            except (plistlib.InvalidFileException, ValueError, ExpatError):
                continue  # an XML file that isn't a Music library
            if not isinstance(data, dict) or not isinstance(data.get("Tracks"), dict):
                continue
            found = True
            by_id: dict[str, Track] = {}
            for tid, t in data["Tracks"].items():
                if not isinstance(t, dict) or t.get("Podcast") or t.get("Movie") or t.get("TV Show"):
                    continue
                tr = _track(t.get("Name"), t.get("Artist") or t.get("Album Artist"), _str(t.get("Album")))
                if tr:
                    by_id[str(t.get("Track ID", tid))] = tr
                    if t.get("Loved") or t.get("Favorited"):
                        lib.likes.append(tr)
            for p in data.get("Playlists") or []:
                if not isinstance(p, dict) or any(p.get(k) for k in ("Master", "Distinguished Kind", "Smart Info",
                                                                      "Smart Criteria", "Folder")):
                    continue
                songs = [by_id[str(i.get("Track ID"))] for i in p.get("Playlist Items") or []
                         if isinstance(i, dict) and str(i.get("Track ID")) in by_id]
                title = _str(p.get("Name")) or "Apple Music playlist"
                lib.playlists.append(Playlist(str(p.get("Playlist Persistent ID") or title), title, songs))
        elif low.endswith(".txt"):
            rows = list(csv.reader(io.StringIO(export.text(name)), delimiter="\t"))
            head = [c.strip().casefold() for c in rows[0]] if rows else []
            if "name" not in head or "artist" not in head:
                continue
            found = True
            ni, ai = head.index("name"), head.index("artist")
            li = head.index("album") if "album" in head else None
            songs = [tr for r in rows[1:] if len(r) > max(ni, ai)
                     and (tr := _track(r[ni], r[ai], r[li] if li is not None and len(r) > li else None))]
            title = PurePosixPath(name).stem
            lib.playlists.append(Playlist(f"txt:{title}", title, songs))
    return _finish(lib) if found else None


# ---- YouTube Music: Google Takeout, "YouTube and YouTube Music" ------------------------------------------------
# Folder and file names follow the account's language, so files are recognised by their header row:
#   playlists/<title>-videos.csv: "Video ID,Playlist Video Creation Timestamp" (older exports: a playlist block,
#     a blank line, then "Video Id,..."). Video ids only, no titles.
#   music (library and uploads)/music library songs.csv: Video ID, Song Title, Album Title, Artist Name 1, ...
#   subscriptions/subscriptions.csv: Channel Id, Channel Url, Channel Title.
_VIDEO_ID = re.compile(r"^[\w-]{11}$")
_SKIP_LISTS = {"watch later"}
_LIKED_LISTS = {"liked music"}


def _playlist_title(path: str) -> str:
    stem = PurePosixPath(path).stem
    return re.sub(r"(?i)[-_ ]+videos?$", "", stem).strip() or stem


def _takeout(export: Export) -> Library | None:
    library: dict[str, Track] = {}
    lists: list[tuple[str, list[str]]] = []
    artists: list[dict] = []
    for name in export.names():
        if not name.lower().endswith(".csv"):
            continue
        rows = list(csv.reader(io.StringIO(export.text(name))))
        if not rows:
            continue
        head = [c.strip().casefold() for c in rows[0]]
        if head[:1] == ["channel id"] or (PurePosixPath(name).name.lower() == "subscriptions.csv" and len(head) >= 3):
            for r in rows[1:]:
                if len(r) >= 3 and r[0].strip().startswith("UC") and r[2].strip():
                    artists.append({"name": r[2].strip(), "artist_id": r[0].strip()})
            continue
        if "video id" in head and "song title" in head:
            vi, ti = head.index("video id"), head.index("song title")
            al = head.index("album title") if "album title" in head else None
            arts = [i for i, c in enumerate(head) if c.startswith("artist name")]
            for r in rows[1:]:
                vid = r[vi].strip() if len(r) > vi else ""
                if _VIDEO_ID.match(vid) and len(r) > ti and r[ti].strip():
                    library[vid] = Track(title=r[ti].strip(), video_id=vid,
                                         artists=[r[i].strip() for i in arts if len(r) > i and r[i].strip()],
                                         album=(r[al].strip() or None) if al is not None and len(r) > al else None)
            continue
        start = next((i for i, r in enumerate(rows[:12]) if r and r[0].strip().casefold() == "video id"), None)
        if start is None:
            continue  # playlists.csv (the list of playlists) or a file that isn't a playlist
        ids = [r[0].strip() for r in rows[start + 1:] if r and _VIDEO_ID.match(r[0].strip())]
        lists.append((name, ids))
    if not (library or lists or artists):
        return None
    lib = Library("youtube")
    lib.likes = list(library.values())  # songs saved to your YouTube Music library, liked songs among them
    for path, ids in lists:
        title = _playlist_title(path)
        if title.casefold() in _SKIP_LISTS:
            continue
        songs = [library.get(v) or Track(title="", video_id=v) for v in ids]
        if title.casefold() in _LIKED_LISTS:
            lib.likes.extend(songs)
        else:
            lib.playlists.append(Playlist(f"file:{PurePosixPath(path).name}", title, songs))
    lib.artists = artists
    return _finish(lib)


def _str(v) -> str:
    return "" if v is None else str(v).strip()


def _list(data) -> list[dict]:
    return [x for x in data if isinstance(x, dict)] if isinstance(data, list) else []


def _finish(lib: Library) -> Library:
    """No song twice within a playlist, no like or artist twice."""
    for p in lib.playlists:
        p.songs = _dedupe(p.songs)
    lib.likes = _dedupe(lib.likes)
    seen, artists = set(), []
    for a in lib.artists:
        k = a.get("artist_id") or a["name"].casefold()
        if k not in seen:
            seen.add(k)
            artists.append(a)
    lib.artists = artists
    return lib

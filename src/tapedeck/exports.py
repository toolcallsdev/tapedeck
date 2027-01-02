"""Read the account export a person downloads from Spotify, Apple or Google into playlists, liked songs and artists.

An export arrives as the zip the service sends (zips inside it are opened too), as the folder it unpacks to, or as
the few files a browser picked out of that folder. Only the library files described above each reader are read;
everything else in the export (account details, videos) is never opened. The one exception is Spotify's listening
history, read into `Library.history` so Tapedeck can show it apart from its own stats.

Where each format comes from: `docs/import-formats.md`.
"""
import csv
import functools
import io
import json
import math
import plistlib
import re
import tempfile
import time
import zipfile
import zlib
from collections.abc import Callable
from contextlib import ExitStack
from dataclasses import dataclass, field
from datetime import UTC, datetime
from pathlib import Path, PurePosixPath
from typing import BinaryIO, Self
from urllib.parse import parse_qs, urlsplit
from xml.parsers.expat import ExpatError

from .models import Track

MAX_FILE = 100 * 1024 * 1024    # one file inside an export; a library file is tens of MB even for 20,000 songs
MAX_TOTAL = 512 * 1024 * 1024   # everything read from one export, so a zip bomb can't fill memory
MAX_ENTRIES = 200_000           # files listed across the export and the zips inside it
MAX_DEPTH = 2                   # zips inside zips: Apple's export goes outer → Apple_Media_Services → Tracks.json.zip
MAX_NESTED = 20                 # zips inside zips opened per export (Apple's: 2, or a few "Part N of M")
NESTED_MAX = 2 * 1024 ** 3      # every zip inside a zip of one export together, copied out once to temporary files
READ_SUFFIXES = (".json", ".csv", ".xml", ".txt")
HEAD = 64 * 1024                # what a reader looks at to decide whether a file is one of the library files
PEEK_TOTAL = 256 * 1024 * 1024  # all the heads looked at in one export (200,000 entries x 64 KB would be 12 GB)
Opener = Callable[[], BinaryIO]


class _LimitError(ValueError):
    """A size, count, or nesting limit was exceeded — never swallowed by format detectors."""


_ARCHIVE_ERRORS = (
    zipfile.BadZipFile,
    zipfile.LargeZipFile,
    zlib.error,
    RuntimeError,
    NotImplementedError,
    EOFError,
)


def _archive_error(e: BaseException) -> ValueError:
    return ValueError(f"Part of that export is damaged or unreadable ({type(e).__name__}). "
                      "Download it again and retry.")


@dataclass
class Playlist:
    key: str          # stable id within the service, so importing the same export again reuses the playlist
    name: str
    songs: list[Track] = field(default_factory=list)


@dataclass
class Play:
    """One listen on the service the export came from (never a Tapedeck listen)."""
    ts: float         # when it ended, UTC seconds, floored to the minute (the older Spotify file has no seconds)
    title: str
    artist: str
    album: str | None
    ms: int           # how long it played
    spotify_id: str | None = None


@dataclass
class Library:
    service: str      # "spotify" | "apple" | "youtube"
    playlists: list[Playlist] = field(default_factory=list)
    likes: list[Track] = field(default_factory=list)
    artists: list[dict] = field(default_factory=list)   # {"name", "artist_id"?}
    history: list[Play] = field(default_factory=list)   # listening history, kept apart from the library


class Export:
    """The readable files of one export, by path inside it ("/"-separated). A file is opened only when a reader asks
    for it: first its head, to see whether it is a library file at all, then (if it is) the whole file."""

    def __init__(self, files: dict[str, Opener], stack: ExitStack | None = None):
        self.files = files
        self.total = 0
        self.peeked = 0
        self._stack = stack or ExitStack()  # the zips and temporary files the openers keep open

    def close(self) -> None:
        self._stack.close()

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *exc) -> None:
        self.close()

    @classmethod
    def from_files(cls, files: dict[str, bytes], zips: dict[str, bytes] | None = None) -> "Export":
        """Files picked out of an unpacked export folder; `zips` are zips inside it (Apple's Tracks.json.zip)."""
        if len(files) + len(zips or {}) > MAX_ENTRIES:
            raise _LimitError("Those are too many files to be a music export")
        if any(len(b) > MAX_FILE for b in files.values()):
            raise _LimitError("A file in that export is too large to be a music library")
        walk = _Walk()
        try:
            out: dict[str, Opener] = {_clean(p): (lambda b=b: io.BytesIO(b)) for p, b in files.items() if _clean(p)}
            walk.entries = len(out)
            for p, b in (zips or {}).items():
                walk.nested += 1
                if walk.nested > MAX_NESTED:
                    raise _LimitError("Those are too many zips to be a music export")
                try:
                    inner = walk.stack.enter_context(walk.open_zip(io.BytesIO(b)))
                    out.update(_zip_files(inner, _clean(p) + "/", 1, walk))
                except _ARCHIVE_ERRORS:
                    continue
        except BaseException:
            walk.stack.close()  # nothing returned, so nothing else would close what was opened
            raise
        return cls(out, walk.stack)

    @classmethod
    def from_path(cls, path: Path) -> "Export":
        path = Path(path)
        walk = _Walk()
        try:
            if path.is_dir():
                out: dict[str, Opener] = {}
                for f in sorted(path.rglob("*")):
                    if not f.is_file():
                        continue
                    walk.entries += 1
                    if walk.entries > MAX_ENTRIES:
                        raise _LimitError("That folder has too many files to be a music export")
                    rel = f.relative_to(path).as_posix()
                    if f.suffix.lower() == ".zip":
                        walk.nested += 1
                        if walk.nested > MAX_NESTED:
                            raise _LimitError("That folder has too many zips to be a music export")
                        try:
                            inner = walk.stack.enter_context(walk.open_zip(f))
                            out.update(_zip_files(inner, rel + "/", 0, walk))
                        except _ARCHIVE_ERRORS:
                            continue
                    elif f.suffix.lower() in READ_SUFFIXES:
                        out[rel] = (lambda f=f: f.open("rb"))
                    if len(out) > MAX_ENTRIES:
                        raise _LimitError("That folder has too many files to be a music export")
                return cls(out, walk.stack)
            if zipfile.is_zipfile(path):
                try:
                    return cls(_zip_files(walk.stack.enter_context(walk.open_zip(path)), "", 0, walk), walk.stack)
                except _ARCHIVE_ERRORS as e:
                    raise _archive_error(e) from e
        except BaseException:
            walk.stack.close()
            raise
        walk.stack.close()
        if path.suffix.lower() in READ_SUFFIXES:  # a single Library.xml or playlist file
            return cls({path.name: lambda: path.open("rb")})
        raise ValueError("Choose the zip file or folder your music service sent you")

    @classmethod
    def from_open(cls, f) -> "Export":
        """The zip in an open file, which may have no name on disk."""
        walk = _Walk()
        try:
            if not zipfile.is_zipfile(f):
                raise ValueError("Choose the zip file or folder your music service sent you")
            try:
                return cls(_zip_files(walk.stack.enter_context(walk.open_zip(f)), "", 0, walk), walk.stack)
            except _ARCHIVE_ERRORS as e:
                raise _archive_error(e) from e
        except BaseException:
            walk.stack.close()
            raise

    def names(self) -> list[str]:
        return list(self.files)

    def head(self, name: str, n: int = HEAD) -> bytes:
        """The first `n` bytes, to tell a library file from anything else without reading all of it."""
        with self.files[name]() as f:
            data = f.read(n)
        self.peeked += len(data)
        if self.peeked > PEEK_TOTAL:
            raise _LimitError("That export has too many files to look through. Choose the export your music service sent you.")
        return data

    def head_text(self, name: str, n: int = HEAD) -> str:
        """The head as text, cut back to its last whole line (any line ending: \n, \r\n or \r), lines joined by \n."""
        raw = self.head(name, n)
        lines = _lines(_decode(raw)).split("\n")
        return "\n".join(lines if len(raw) < n else lines[:-1])

    def read(self, name: str) -> bytes:
        data = _read_capped(self.files[name]())
        self.total += len(data)
        if self.total > MAX_TOTAL:
            raise _LimitError("That export is too large to be a music library")
        return data

    def text(self, name: str) -> str:
        """The whole file as text, line endings made \n (a text export may use \r alone)."""
        return _lines(_decode(self.read(name)))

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


def _declared_entries(f) -> int:
    """The entry count a zip's end record declares (zip64 included), using the reader ZipFile itself uses. 0 when
    there is no end record: ZipFile then refuses the file as BadZipFile."""
    try:
        end = zipfile._EndRecData(f)
    except OSError:
        return 0
    return int(end[zipfile._ECD_ENTRIES_TOTAL]) if end else 0


def _lines(text: str) -> str:
    """\r\n and \r made \n. Not str.splitlines: that also splits at U+2028, U+2029 and U+0085, which a song or
    playlist name may contain and which JSON allows unescaped."""
    return text.replace("\r\n", "\n").replace("\r", "\n")


def _decode(raw: bytes) -> str:
    """UTF-16 when it starts with a byte-order mark (the Music app's text export), else UTF-8."""
    if raw[:2] in (b"\xff\xfe", b"\xfe\xff"):
        return raw[:len(raw) - len(raw) % 2].decode("utf-16", errors="replace")
    return raw.decode("utf-8-sig", errors="replace")


def _clean(p: str) -> str:
    parts = [x for x in str(p).replace("\\", "/").split("/") if x not in ("", ".", "..")]
    return "/".join(parts)


def _read_capped(f) -> bytes:
    """Read at most MAX_FILE bytes. A zip entry's declared size can lie, so the cap is on what is actually read."""
    with f:
        data = f.read(MAX_FILE + 1)
    if len(data) > MAX_FILE:
        raise _LimitError("A file in that export is too large to be a music library")
    return data


class _Walk:
    """One export's walk through its zips: what it keeps open, and the counts the limits apply to."""

    def __init__(self):
        self.stack = ExitStack()
        # memory up to 4 MB, then disk; every one is entered on `stack`, which closes it
        self.temp = functools.partial(tempfile.SpooledTemporaryFile, max_size=4 * 1024 * 1024)
        self.entries = 0
        self.nested = 0
        self.spooled = 0

    def open_zip(self, src) -> zipfile.ZipFile:
        """Open a zip after checking how many entries its end record declares: ZipFile reads the whole central
        directory into memory at once (about 440 bytes an entry), so a zip of a million empty entries is refused
        here, before that read, instead of after."""
        if isinstance(src, (str, Path)):
            with open(src, "rb") as f:
                declared = _declared_entries(f)
        else:
            declared = _declared_entries(src)
            src.seek(0)
        if self.entries + declared > MAX_ENTRIES:
            raise _LimitError("That zip has too many files to be a music export")
        return zipfile.ZipFile(src)

    def spool(self, z: zipfile.ZipFile, info: zipfile.ZipInfo):
        """Copy a zip inside a zip out once (memory up to 4 MB, then a temporary file), so reading its files
        doesn't decompress the outer entry again on every seek. Stops once this export's copies pass NESTED_MAX,
        whatever the entries claim."""
        f = self.stack.enter_context(self.temp())
        with z.open(info) as src:
            while chunk := src.read(1024 * 1024):
                self.spooled += len(chunk)
                if self.spooled > NESTED_MAX:
                    raise _LimitError("A zip inside that export is too large")
                f.write(chunk)
        f.seek(0)
        return f


def _zip_files(z: zipfile.ZipFile, prefix: str, depth: int, walk: _Walk) -> dict[str, Callable[[], bytes]]:
    out: dict[str, Callable[[], bytes]] = {}
    for info in z.infolist():
        walk.entries += 1
        if walk.entries > MAX_ENTRIES:
            raise _LimitError("That zip has too many files to be a music export")
        if info.is_dir():
            continue
        name = _clean(prefix + info.filename)
        low = name.lower()
        if low.endswith(".zip"):  # Apple's export is a zip of zips
            if depth >= MAX_DEPTH or walk.spooled + info.file_size > NESTED_MAX:
                continue
            walk.nested += 1
            if walk.nested > MAX_NESTED:
                raise _LimitError("That zip has too many zips inside it to be a music export")
            try:
                inner = walk.stack.enter_context(walk.open_zip(walk.spool(z, info)))
                out.update(_zip_files(inner, name + "/", depth + 1, walk))
            except _ARCHIVE_ERRORS:
                continue
        elif low.endswith(READ_SUFFIXES) and not PurePosixPath(name).name.startswith("._"):
            out[name] = (lambda info=info, z=z: z.open(info))
    return out


def read(export: Export) -> Library:
    """Whichever service this export is from, as a Library. Raises ValueError for anything else."""
    csv.field_size_limit(MAX_FILE)  # a long field (a playlist description) is fine; the default stops at 128 KB
    for detect in (_spotify, _apple_privacy, _apple_xml, _takeout):
        try:
            lib = detect(export)
        # A damaged or odd file says so, no 500: a cut-off download (zlib.error), an encrypted entry (RuntimeError),
        # a compression Python can't read (NotImplementedError).
        except (*_ARCHIVE_ERRORS, csv.Error, UnicodeError) as e:
            raise _archive_error(e) from e
        if lib is not None:
            return lib
    raise ValueError("Tapedeck can't find a Spotify, Apple Music or YouTube Music library in that export")


def _track(title, artist, album=None, **extra) -> Track | None:
    title, artist, album = _str(title), _str(artist), _str(album)
    if not title:
        return None
    return Track(title=title, artists=[artist] if artist else [], album=album or None, **extra)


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


# Listening history ("Streaming History" for the past year, "Extended streaming history" for life). Spotify's support
# page doesn't list the JSON keys; these are the ones the files are known to use, both a list of one object per play:
#   StreamingHistory_music_0.json: endTime "YYYY-MM-DD HH:MM" (UTC), artistName, trackName, msPlayed
#   Streaming_History_Audio_2019-2021_0.json / endsong_0.json: ts (ISO, UTC), ms_played, master_metadata_track_name,
#     master_metadata_album_artist_name, master_metadata_album_album_name, spotify_track_uri
# A row missing what it needs (a podcast has no track name) is skipped, never guessed.
_SPOTIFY_HISTORY = re.compile(r"^(streaming_?history|endsong)", re.IGNORECASE)
MIN_PLAY_MS = 30_000  # Spotify itself doesn't count a play under 30 seconds as a stream
MAX_PLAY_MS = 2**31 - 1  # 24 days: a longer one is no play, and could be a number the database can't hold
PLAY_HALF_LIFE_MS = 2 * 365 * 24 * 60 * 60 * 1000  # 2-year half-life for imported taste history decay
PLAY_HALF_LIFE_S = PLAY_HALF_LIFE_MS / 1000.0
YOUTUBE_PLAY_MS = 180_000  # Takeout watch history has no play duration; use a 3-minute nominal duration


def decay_weight(ts: float, now: float | None = None) -> float:
    """2-year half-life decay weight (matching Aurral's PLAY_HALF_LIFE_MS) for an imported play timestamp."""
    ref = time.time() if now is None else now
    age_ms = max(0.0, (ref - float(ts)) * 1000.0)
    return math.pow(0.5, age_ms / PLAY_HALF_LIFE_MS)


def _play_time(v) -> float | None:
    """UTC seconds, floored to the minute, from "2021-03-01 12:30", "2021-03-01T12:30:45Z" or similar."""
    try:
        d = datetime.fromisoformat(str(v).strip().replace(" ", "T", 1))
    except ValueError:
        return None
    d = d.replace(tzinfo=UTC) if d.tzinfo is None else d.astimezone(UTC)
    return float(int(d.timestamp()) // 60 * 60)


def _plays(data) -> list[Play]:
    out = []
    for r in _list(data):
        title = _str(r.get("master_metadata_track_name") or r.get("trackName"))
        artist = _str(r.get("master_metadata_album_artist_name") or r.get("artistName"))
        ms = r.get("ms_played", r.get("msPlayed"))
        ts = _play_time(r.get("ts") or r.get("endTime"))
        if not (title and artist) or ts is None or isinstance(ms, bool) or not isinstance(ms, (int, float)):
            continue
        if not MIN_PLAY_MS <= ms <= MAX_PLAY_MS:
            continue
        out.append(Play(ts, title, artist, _str(r.get("master_metadata_album_album_name")) or None, int(ms),
                        _spotify_id(r.get("spotify_track_uri"))))
    return out


def _spotify(export: Export) -> Library | None:
    lists = [n for n in export.names() if _SPOTIFY_PLAYLIST.match(PurePosixPath(n).name)]
    library = export.find("YourLibrary.json")
    history = [n for n in export.names() if n.lower().endswith(".json") and _SPOTIFY_HISTORY.match(PurePosixPath(n).name)
               and not re.search(r"podcast|video", PurePosixPath(n).name, re.IGNORECASE)]
    if not lists and not library and not history:
        return None
    lib = Library("spotify")
    for name in history:
        lib.history.extend(_plays(export.json(name)))
    seen_keys: dict[str, int] = {}
    for name in lists:
        data = export.json(name)
        for p in _seq(data.get("playlists") if isinstance(data, dict) else None):
            if not isinstance(p, dict):
                continue
            songs = []
            for item in _seq(p.get("items")):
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
        for t in _seq(data.get("tracks")):
            tr = isinstance(t, dict) and _track(t.get("track"), t.get("artist"), _str(t.get("album")),
                                                spotify_id=_spotify_id(t.get("uri")))
            if tr:
                lib.likes.append(tr)
        for a in _seq(data.get("artists")):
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
            ids = _seq(p.get("Playlist Item Identifiers"))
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
_TXT_NAME = {"name", "nom", "titre", "nombre", "título", "titel", "nome", "titolo"}
_TXT_ARTIST = {"artist", "artiste", "artista", "künstler", "interprète", "interprete"}


def _txt_columns(header: str) -> tuple[int, int, int | None] | None:
    """(name, artist, album) column numbers of a Music text export's header row, or None if it isn't one."""
    head = [c.strip().casefold() for c in header.split("\t")]
    ni = next((i for i, c in enumerate(head) if c in _TXT_NAME), None)
    ai = next((i for i, c in enumerate(head) if c in _TXT_ARTIST), None)
    if ni is None or ai is None:
        return None
    return ni, ai, next((i for i, c in enumerate(head) if c in ("album", "álbum")), None)


def _apple_xml(export: Export) -> Library | None:
    lib = Library("apple")
    found = False
    for name in export.names():
        low = name.lower()
        if low.endswith(".xml"):
            head = export.head(name, 4096)  # a Music library says so at the top; anything else is never read
            if b"<plist" not in head or b"Major Version" not in head:
                continue
            raw = export.read(name)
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
                tr = _track(t.get("Name"), t.get("Artist") or t.get("Album Artist"), t.get("Album"))
                if tr:
                    by_id[str(t.get("Track ID", tid))] = tr
                    if t.get("Loved") or t.get("Favorited"):
                        lib.likes.append(tr)
            for p in _seq(data.get("Playlists")):
                if not isinstance(p, dict) or any(p.get(k) for k in ("Master", "Distinguished Kind", "Smart Info",
                                                                      "Smart Criteria", "Folder")):
                    continue
                songs = [by_id[str(i.get("Track ID"))] for i in _seq(p.get("Playlist Items"))
                         if isinstance(i, dict) and str(i.get("Track ID")) in by_id]
                title = _str(p.get("Name")) or "Apple Music playlist"
                lib.playlists.append(Playlist(str(p.get("Playlist Persistent ID") or title), title, songs))
        elif low.endswith(".txt"):
            if _txt_columns(export.head_text(name, 4096).split("\n", 1)[0].rstrip("\r")) is None:
                continue  # not a Music playlist export: never read in full
            rows = list(csv.reader(io.StringIO(export.text(name)), delimiter="\t"))
            cols = _txt_columns("\t".join(rows[0])) if rows else None
            if cols is None:
                continue
            found = True
            ni, ai, li = cols
            songs = [tr for r in rows[1:] if len(r) > max(ni, ai)
                     and (tr := _track(r[ni], r[ai], r[li] if li is not None and len(r) > li else None))]
            title = PurePosixPath(name).stem
            lib.playlists.append(Playlist(f"txt:{title}", title, songs))
    return _finish(lib) if found else None


# ---- YouTube Music: Google Takeout, "YouTube and YouTube Music" ------------------------------------------------
# Takeout translates folder names, file names and header rows into the account's language, so each CSV is recognised
# by the shape of its rows, from its first 64 KB, before it is read in full:
#   playlists/<title>-videos.csv: a header ("Video ID,Playlist Video Creation Timestamp"), then one 11-character video
#     id per row and a time (older exports: a playlist block and a blank line first). Video ids only, no titles.
#   music (library and uploads)/music library songs.csv: Video ID, Song Title, Album Title, Artist Name 1, ...
#     (four or more columns, a video id first).
#   subscriptions/subscriptions.csv: Channel Id, Channel Url, Channel Title (a UC... channel id first).
# The videos you uploaded have files with a video id first and many columns too (video metadata/videos.csv: Video ID,
# Approx Duration (ms), ..., Channel ID, ...; their texts and drafts: Video ID, a time, ...). They are not songs.
_VIDEO_ID = re.compile(r"^[A-Za-z0-9_-]{11}$")
_CHANNEL_ID = re.compile(r"^UC[A-Za-z0-9_-]{22}$")
_TIME = re.compile(r"^\d{4}-\d\d-\d\d[T ]\d\d:")
_SKIP_LISTS = {"watch later"}
_LIKED_LISTS = {"liked music"}
_YOUTUBE_WATCH_HOSTS = frozenset({"music.youtube.com", "www.youtube.com", "youtube.com"})
_YOUTUBE_HEADERS = frozenset({"YouTube Music", "YouTube"})
_ISO_TIMESTAMP = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$")
_TOPIC_ARTIST = re.compile(r"^(.+?)\s+-\s+Topic$")
_WATCHED_PREFIX = re.compile(
    r"^(?:Watched|Listened to|Viste|Has visto|Vous avez regardé|Angesehen:|Gesehen:|Assistiu|Regardé)\s+",
    re.IGNORECASE,
)


def _is_youtube_history_head(head: str) -> bool:
    """Fast 64 KB sniff before loading a JSON file in full: localized Takeout watch history is a JSON array
    whose entries carry `header`, `titleUrl`, and `time`."""
    stripped = head.lstrip()
    return (
        stripped.startswith("[")
        and '"header"' in head
        and '"titleUrl"' in head
        and '"time"' in head
        and "YouTube" in head
    )


def is_youtube_history(data) -> bool:
    """Detect localized Google Takeout YouTube / YouTube Music watch-history JSON by row schema."""
    if not isinstance(data, list):
        return False
    return any(
        isinstance(row, dict)
        and row.get("header") in _YOUTUBE_HEADERS
        and isinstance(row.get("titleUrl"), str)
        and isinstance(row.get("time"), str)
        for row in data
    )


def _parse_youtube_watch_url(raw: str) -> tuple[str, str | None] | None:
    """Return (hostname, video_id) for https://(music.|www.)?youtube.com/watch URLs, rejecting Shorts/others."""
    try:
        parsed = urlsplit(raw)
    except ValueError:
        return None
    if parsed.scheme != "https" or parsed.hostname not in _YOUTUBE_WATCH_HOSTS or parsed.path != "/watch":
        return None
    vid = (parse_qs(parsed.query).get("v") or [None])[0]
    return parsed.hostname, vid if isinstance(vid, str) and _VIDEO_ID.fullmatch(vid) else None


def _parse_iso_timestamp(raw: str) -> float | None:
    if not isinstance(raw, str) or not _ISO_TIMESTAMP.fullmatch(raw):
        return None
    try:
        dt = datetime.fromisoformat(raw)
    except ValueError:
        return None
    if dt.strftime("%Y-%m-%d") != raw[:10]:
        return None
    return float(dt.astimezone(UTC).timestamp())


def _extract_youtube_artist(raw_subtitles, hostname: str) -> str:
    if not isinstance(raw_subtitles, list):
        return ""
    subs = [s for s in raw_subtitles if isinstance(s, dict)]
    if len(subs) != 1:
        return ""
    label = subs[0].get("name")
    if not isinstance(label, str) or not label.strip():
        return ""
    m = _TOPIC_ARTIST.match(label.strip())
    if m:
        return m.group(1).strip()
    if hostname == "music.youtube.com":
        return label.strip()
    return ""


def _clean_youtube_title(raw_title) -> str:
    text = _str(raw_title)
    if not text:
        return ""
    cleaned = _WATCHED_PREFIX.sub("", text).strip()
    if cleaned.lower().startswith(("http://", "https://")):
        return ""
    return cleaned or text


def youtube_takeout_plays(data) -> list[Play]:
    """Extract YouTube Music music plays from a Takeout watch-history JSON array, ignoring non-music videos,
    Shorts, and rows with missing or invalid timestamps."""
    if not isinstance(data, list):
        return []
    out: list[Play] = []
    for row in data:
        if not isinstance(row, dict) or row.get("header") != "YouTube Music":
            continue
        url = row.get("titleUrl")
        raw_time = row.get("time")
        if not isinstance(url, str) or not isinstance(raw_time, str):
            continue
        ts = _parse_iso_timestamp(raw_time)
        if ts is None:
            continue
        parsed_url = _parse_youtube_watch_url(url)
        if parsed_url is None:
            continue
        hostname, _ = parsed_url
        artist = _extract_youtube_artist(row.get("subtitles"), hostname)
        if not artist:
            continue
        title = _clean_youtube_title(row.get("title")) or artist
        out.append(Play(ts=ts, title=title, artist=artist, album=None, ms=YOUTUBE_PLAY_MS))
    return out


def tally_plays(plays: list[Play], now: float | None = None, limit: int = 5000) -> list[dict]:
    """Aggregate imported plays into decayed artist taste weights using PLAY_HALF_LIFE_MS."""
    ref = time.time() if now is None else now
    tallies: dict[str, dict] = {}
    for p in plays:
        name = _str(p.artist)
        if not name:
            continue
        k = name.casefold()
        entry = tallies.get(k)
        if entry is None:
            entry = {
                "name": name,
                "plays": 0,
                "score": 0.0,
                "first_played_at": p.ts,
                "last_played_at": p.ts,
            }
            tallies[k] = entry
        entry["plays"] += 1
        entry["score"] += decay_weight(p.ts, ref)
        entry["first_played_at"] = min(entry["first_played_at"], p.ts)
        entry["last_played_at"] = max(entry["last_played_at"], p.ts)
    ranked = sorted(
        ({**e, "score": round(e["score"], 3)} for e in tallies.values()),
        key=lambda a: (-a["score"], -a["plays"], a["name"].casefold()),
    )
    return ranked[:limit]


def _playlist_title(path: str) -> str:
    stem = PurePosixPath(path).stem
    # Only from where a run of dashes starts: tried from each dash of a long one, it takes time with the square of its length.
    return re.sub(r"(?i)(?<![-_ ])[-_ ]+videos?$", "", stem).strip() or stem


def _your_video(row: list[str]) -> bool:
    """A row about a video you uploaded yourself: your channel's id is in it, or a time where a song has its title."""
    return any(_CHANNEL_ID.match(c.strip()) for c in row[1:]) or any(_TIME.match(c.strip()) for c in row[1:2])


def _takeout_kind(rows: list[list[str]]) -> tuple[str, int] | None:
    """("subs" | "library" | "playlist", the header row's index) from a CSV's first rows, or None. Takeout always
    writes a header first; an older playlist export puts a playlist block, a blank line, then the video header. A
    file is judged by at least half of the rows under the header, so one odd row (a song with no artist) doesn't hide it."""
    heads = [0] + [i + 1 for i, r in enumerate(rows[:12]) if not any(c.strip() for c in r)]
    for h in heads:
        data = [r for r in rows[h + 1:h + 6] if any(c.strip() for c in r)]
        if h >= len(rows) or not data:
            continue
        most = (len(data) + 1) // 2  # at least half
        if sum(len(r) >= 3 and bool(_CHANNEL_ID.match(r[0].strip())) for r in data) >= most:
            return "subs", h
        ids = [r for r in data if _VIDEO_ID.match(r[0].strip())]
        if len(ids) >= most:
            half = (len(ids) + 1) // 2
            if sum(len(r) >= 4 for r in ids) < half:
                return "playlist", h
            return None if sum(_your_video(r) for r in ids) >= half else ("library", h)
    return None


def _takeout(export: Export) -> Library | None:
    library: dict[str, Track] = {}
    lists: list[tuple[str, list[str]]] = []
    artists: list[dict] = []
    history: list[Play] = []
    found_history_file = False
    for name in export.names():
        low = name.lower()
        if low.endswith(".json"):
            if not _is_youtube_history_head(export.head_text(name)):
                continue
            try:
                data = export.json(name)
            except ValueError:
                continue
            if is_youtube_history(data):
                found_history_file = True
                history.extend(youtube_takeout_plays(data))
            continue
        if not low.endswith(".csv"):
            continue
        kind = _takeout_kind(list(csv.reader(io.StringIO(export.head_text(name)))))
        if kind is None:
            continue  # not a library file (comments, the list of playlists, ...): never read in full
        what, at = kind
        rows = list(csv.reader(io.StringIO(export.text(name))))[at:]
        if what == "subs":
            for r in rows[1:]:
                if len(r) >= 3 and _CHANNEL_ID.match(r[0].strip()) and r[2].strip():
                    artists.append({"name": r[2].strip(), "artist_id": r[0].strip()})
        elif what == "library":
            head = [c.strip().casefold() for c in rows[0]]
            # English headers name the columns; other languages keep Takeout's order: id, title, album, artists
            ti = head.index("song title") if "song title" in head else 1
            al = head.index("album title") if "album title" in head else 2
            arts = [i for i, c in enumerate(head) if c.startswith("artist name")] or list(range(3, len(head) or 4))
            for r in rows[1:]:
                vid = r[0].strip() if r else ""
                if _VIDEO_ID.match(vid) and len(r) > ti and r[ti].strip():
                    library[vid] = Track(title=r[ti].strip(), video_id=vid,
                                         artists=[r[i].strip() for i in arts if len(r) > i and r[i].strip()],
                                         album=(r[al].strip() or None) if len(r) > al else None)
        else:
            lists.append((name, [r[0].strip() for r in rows[1:] if r and _VIDEO_ID.match(r[0].strip())]))
    if not (library or lists or artists or history or found_history_file):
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
    lib.history = history
    return _finish(lib)


def _str(v) -> str:
    """Text from a JSON value that should be text: numbers become text, a list of names becomes "a, b"."""
    if isinstance(v, list):
        return ", ".join(x for x in (_str(i) for i in v) if x)
    return "" if v is None or isinstance(v, dict) else str(v).strip()


def _seq(data) -> list:
    return data if isinstance(data, list) else []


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

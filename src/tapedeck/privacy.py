"""The one place that decides what an agent may see.

Scopes: "owner" sees everything. "agent" (MCP, the agent token, the CLI run by an agent) never sees a song,
artist or album the owner marked private in anything *personal*: library, feed, likes, taste, download jobs.
It never sees file paths or timestamped history, and can't read or change the rules themselves.

The rules also hold on the admin pages: an admin who isn't the owner doesn't see which hidden songs the owner plays or
downloads (admin.py, with this module's Filter). The library is shared, without those downloads (service.Deck).

Public catalog results (search, album, artist, radio pages) are NOT filtered: they are the same for everyone,
and an empty search for an artist would itself reveal that the artist is hidden. Instead, catalog items never
carry personal marks (owned/liked) for private things in agent scope. Every read in service.Deck goes through
Filter, so no route or tool can forget it.

Two more rules close probing tricks: a song an agent itself asked to download is never hidden from that agent as a
download (it already knows it, and hiding it would reveal the privacy rule), though what the owner plays and likes is, and
what agents may do at all is set by the owner's permissions (PERMISSIONS below), enforced in service.Deck.
"""
import re

from .match import norm

SCOPES = ("owner", "agent")

# What agents may do, owner-editable on the web Privacy page. Values: True/False, or for undo "off"/"own"/"all".
PERMISSIONS = {
    "library": True,     # see tapedeck's downloads
    "feed": True,        # see the Genius feed and top artists
    "likes": True,       # see liked songs
    "download": True,    # queue downloads into the library
    "jobs": True,        # see download activity
    "undo": "own",       # remove downloads: "off", only jobs an agent started ("own"), or any job ("all")
}


def key(name: str | None) -> str:
    """Compact comparison key for artist/album names: case, accents, punctuation and spaces ignored.
    Names made only of punctuation ("!!!") keep their raw lowercase form so they can still be hidden."""
    k = norm(name or "").replace(" ", "")
    return k or (name or "").strip().lower()


_PLAYLIST_SPLIT = re.compile(r",|&|\s+and\s+|•", re.IGNORECASE)


def split_artists(names) -> list[str]:
    """Library rows and events store "A, B" as one string; rules match each credited artist."""
    if isinstance(names, str):
        names = [names]
    return [a.strip() for n in names or [] for a in str(n).split(",") if a.strip()]


def _artist_candidates(raw_artists, raw_artist=None, *, playlist: bool = False) -> list[str]:
    """Candidate artist names to check against rules: intact names FIRST (so "Tyler, The Creator" matches),
    joined multi-element list (for legacy pre-split rows), then split multi-artist credits."""
    items: list[str] = []
    if isinstance(raw_artists, str):
        items.append(raw_artists)
    elif raw_artists:
        items.extend(str(a) for a in raw_artists if a)
    if isinstance(raw_artist, str) and raw_artist:
        items.append(raw_artist)
    elif raw_artist:
        items.extend(str(a) for a in raw_artist if a)

    out: list[str] = []
    for item in items:
        s = item.strip()
        if s:
            out.append(s)
    if isinstance(raw_artists, (list, tuple)) and len(raw_artists) > 1:
        joined = ", ".join(str(a).strip() for a in raw_artists if str(a).strip())
        if joined:
            out.append(joined)
    for item in items:
        parts = _PLAYLIST_SPLIT.split(item) if playlist else item.split(",")
        for part in parts:
            p = part.strip()
            if p:
                out.append(p)
    return out


class Filter:
    def __init__(self, scope: str, rules: list[dict], exempt: set[str] = frozenset()):
        if scope not in SCOPES:
            raise ValueError(f"unknown scope {scope!r}")
        self.scope = scope
        self.exempt = set(exempt)  # songs this agent asked for itself: never hidden as downloads (hidden_file)
        self.songs = {r["key"] for r in rules if r["kind"] == "song"}
        self.songs.update(v for r in rules for v in (r.get("songs") or "").split())  # on a hidden album
        self.artist_keys = {r["key"] for r in rules if r["kind"] == "artist"}
        self.artist_ids = {r["ref"] for r in rules if r["kind"] == "artist" and r.get("ref")}
        self.album_ids = {r["key"] for r in rules if r["kind"] == "album"}
        self.album_keys = {r["ref"] for r in rules if r["kind"] == "album" and r.get("ref")}
        self._rule_tuples = tuple(sorted((r["kind"], r["key"], r.get("ref") or "", r.get("songs") or "") for r in rules))

    @property
    def owner(self) -> bool:
        return self.scope == "owner"

    @property
    def signature(self) -> str:
        """Stable cache-key signature covering rules (including ref) and exemptions; empty for owner."""
        if self.owner:
            return ""
        return repr((self._rule_tuples, tuple(sorted(self.exempt))))

    def hidden(self, t: dict) -> bool:
        """t is a Track dict (song/album/artist/playlist card) or a library row."""
        if self.owner:
            return False
        if t.get("video_id") and t["video_id"] in self.songs:
            return True
        names = _artist_candidates(t.get("artists"), t.get("artist"), playlist=t.get("kind") == "playlist")
        if t.get("kind") == "artist":
            names.append(t.get("title") or "")
        if any(key(n) in self.artist_keys for n in names if n):
            return True
        if t.get("artist_id") and t["artist_id"] in self.artist_ids:
            return True
        if t.get("album_id") and t["album_id"] in self.album_ids:
            return True
        album = t.get("album") or (t.get("title") if t.get("kind") == "album" else None)
        return bool(album and key(album) in self.album_keys)

    def hidden_file(self, t: dict) -> bool:
        """The same for a song in the library, as a file that is there."""
        return t.get("video_id") not in self.exempt and self.hidden(t)

    def hides_download(self, job: dict, rows: list[dict]) -> bool:
        """`rows` are the library rows this download added. A song without one (it failed, or was there before) may be a
        hidden one, and the download may be named after it, so only a download with all its songs there is shown."""
        if job["status"] != "done" or job["failed"] or len(rows) < max(job["total"] or 0, job["done"] or 0, 1):
            return True
        return any(self.hidden(r) for r in rows)

    def is_private_meta(
        self,
        video_id: str | None,
        artists,
        artist_ids=None,
        album: str | None = None,
        album_id: str | None = None,
    ) -> bool:
        """Fail-closed check against privacy rules (ignores owner scope and agent exemptions).
        Returns True if the metadata matches any rule or lacks fields required to rule out a match."""
        if video_id and video_id in self.songs:
            return True
        if not isinstance(artists, (list, tuple)) or not artists or not all(isinstance(a, str) and a.strip() for a in artists):
            return True
        if self.artist_ids:
            ids = list(artist_ids) if artist_ids is not None else []
            if len(ids) < len(artists) or any(not aid or aid in self.artist_ids for aid in ids):
                return True
        if (self.album_ids and not album_id) or (self.album_keys and not album):
            return True
        if any(key(n) in self.artist_keys for n in _artist_candidates(artists)):
            return True
        if album_id and album_id in self.album_ids:
            return True
        return bool(album and key(album) in self.album_keys)

    def track(self, t: dict) -> dict:
        if self.owner:
            return t
        return {k: v for k, v in t.items() if k not in ("path", "ts", "created")}

    def tracks(self, items: list[dict]) -> list[dict]:
        """Personal lists: private items are dropped entirely."""
        return [self.track(t) for t in items if not self.hidden(t)]

    def catalog(self, items: list[dict], owned: set[str], liked: set[str]) -> list[dict]:
        """Public catalog lists: every item stays, personal marks are added except on private items for agents."""
        out = []
        for t in items:
            t = dict(t)
            if t.get("video_id"):
                visible = not self.hidden(t)  # private items look exactly like ones you don't own: no tell
                t["owned"] = (visible or t["video_id"] in self.exempt) and t["video_id"] in owned
                t["liked"] = visible and t["video_id"] in liked
            out.append(t)
        return out

    def feed(self, shelves: list[dict]) -> list[dict]:
        out = []
        for s in shelves:
            hidden_seeds = any(self.hidden(t) for t in (s.get("seeds") or []))
            if not self.owner and (s.get("owner_only") or (s.get("seed") and self.hidden(s["seed"])) or hidden_seeds):
                continue  # a shelf built from a private song would reveal it ("Because you played …")
            items = self.tracks(s.get("items") or [])
            if items:
                shelf = {k: v for k, v in s.items() if k not in ("items", "seed", "seeds")}
                out.append({**shelf, "items": items})
        return out

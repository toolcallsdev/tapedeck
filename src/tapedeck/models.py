from dataclasses import dataclass, field

UNTITLED = "Unknown song"  # for a play stored without a title: the apps can't read a list with a song that has none


@dataclass
class Track:
    title: str
    artists: list[str] = field(default_factory=list)
    duration: int | None = None  # seconds
    album: str | None = None
    video_id: str | None = None  # YouTube Music
    album_id: str | None = None  # YouTube Music album browseId
    spotify_id: str | None = None
    kind: str = "song"  # "song", "album", "artist" or "playlist" (search/feed results)
    cover: str | None = None  # remote image URL; clients fetch it through /api/cover
    artist_id: str | None = None  # YouTube Music channel id of the first artist (or of an artist result)
    artist_ids: list[str | None] = field(default_factory=list)  # channel ids aligned with `artists`
    playlist_id: str | None = None

    @property
    def artist(self) -> str:
        return ", ".join(self.artists)

    def to_dict(self) -> dict:
        out = {
            "title": self.title,
            "artists": list(self.artists),
            "duration": self.duration,
            "album": self.album,
            "video_id": self.video_id,
            "album_id": self.album_id,
            "spotify_id": self.spotify_id,
            "kind": self.kind,
            "cover": self.cover,
            "artist_id": self.artist_id,
            "playlist_id": self.playlist_id,
        }
        if self.artist_ids:
            out["artist_ids"] = list(self.artist_ids)
        return out

    @classmethod
    def from_dict(cls, d: dict) -> "Track":
        data = {k: v for k, v in d.items() if k in cls.__dataclass_fields__}
        if "artists" in data:
            raw = data["artists"]
            if isinstance(raw, str):
                s = raw.strip()
                data["artists"] = [s] if s else []
            elif isinstance(raw, (list, tuple)):
                data["artists"] = [a.strip() for a in raw if isinstance(a, str) and a.strip()]
            else:
                data["artists"] = []
        return cls(**data)


class Unreachable(Exception):
    """A music service we read from (Spotify, Apple Music) did not answer. The server answers 502 with the message."""

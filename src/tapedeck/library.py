"""Download a YouTube Music track, tag it, and file it where Navidrome looks."""
import errno
import os
import re
import shutil
import sqlite3
import tempfile
import threading
from datetime import UTC, datetime
from pathlib import Path
from typing import ClassVar

import requests

from . import config
from .http_pool import thread_session

_LOG_INITED: set[tuple[Path, int, int]] = set()
_LOG_LOCK = threading.Lock()
_DEFAULT_REQUESTS_GET = requests.get

FORMAT = "140/bestaudio[ext=m4a]"  # AAC m4a: plays natively on iOS, no re-encode


def safe(name: str | None) -> str:
    s = re.sub(r'[/\\:*?"<>|\x00-\x1f]', "_", name or "").strip().strip(".").strip()
    s = s.encode()[:180].decode(errors="ignore").strip()  # APFS caps names at 255 bytes; leave room for "NN " + ".m4a"
    return s or "Unknown"


def target_path(root: Path, album_artist: str, album: str, track: int | None, title: str) -> Path:
    names = [safe(album_artist), safe(album), f"{track:02d} {safe(title)}" if track else safe(title)]
    if os.name == "nt":
        names = _for_windows(root, names)
    return Path(root) / names[0] / names[1] / f"{names[2]}.m4a"


def _for_windows(root: Path, names: list[str]) -> list[str]:
    """Windows takes no path over 259 characters and no name of a device. The longest names are cut, all to one length,
    until the path fits with the id that _place can add; two songs cut to the same name are told apart by that id."""
    room = 259 - len(str(root)) - len("///.m4a") - len(" [aaaaaaaaaaa]")
    sizes = [len(n.encode("utf-16-le")) // 2 for n in names]  # as Windows counts
    most = next((n for n in range(180, 20, -1) if sum(min(size, n) for size in sizes) <= room), 20)
    cut = [n.encode("utf-16-le")[:2 * most].decode("utf-16-le", errors="ignore").rstrip(" .") for n in names]
    return [f"_{n}" if re.match(r"(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]) *(\.|$)", n, re.IGNORECASE) else n for n in cut]


def tag(path: Path, meta: dict, cover: bytes | None = None) -> None:
    from mutagen.mp4 import MP4, MP4Cover
    m = MP4(path)
    fields = {"\xa9nam": "title", "\xa9ART": "artist", "\xa9alb": "album", "aART": "album_artist",
              "\xa9day": "year", "\xa9cmt": "comment"}
    for atom, key in fields.items():
        if meta.get(key):
            m[atom] = [str(meta[key])]
    if meta.get("track"):
        m["trkn"] = [(int(meta["track"]), int(meta.get("total") or 0))]
    if cover and cover[:3] == b"\xff\xd8\xff":
        m["covr"] = [MP4Cover(cover, imageformat=MP4Cover.FORMAT_JPEG)]
    elif cover and cover[:4] == b"\x89PNG":
        m["covr"] = [MP4Cover(cover, imageformat=MP4Cover.FORMAT_PNG)]  # anything else (e.g. WebP) is skipped
    m.save()


def video_of(path: Path) -> str | None:
    """The song a file Tapedeck downloaded holds, from its comment (YTM.meta writes it). None for any other file."""
    from mutagen import MutagenError
    from mutagen.mp4 import MP4
    try:
        comment = (MP4(path).get("\xa9cmt") or [""])[0]
    except MutagenError:
        return None
    found = re.match(r"ytm:(\S+)", comment)
    return found[1] if found else None


def _place(dest: Path, video_id: str) -> Path:
    """Where this song goes: `dest`, or a name with its id when another recording has that one (the clean and the explicit
    release of an album have the same titles and track numbers)."""
    return dest if video_of(dest) in (None, video_id) else dest.with_name(f"{dest.stem} [{video_id}].m4a")


def fetch_audio(video_id: str, workdir: Path) -> tuple[Path, dict]:
    import yt_dlp
    opts = config.ytdl_opts(format=FORMAT, outtmpl=str(workdir / "%(id)s.%(ext)s"), noprogress=True, retries=10)
    with yt_dlp.YoutubeDL(opts) as y:
        info = y.extract_info(f"https://music.youtube.com/watch?v={video_id}", download=True)
    return Path(info["requested_downloads"][0]["filepath"]), info


def fetch_cover(url: str | None) -> bytes | None:
    if not url:
        return None
    url = re.sub(r"=w\d+-h\d+.*$", "=w1200-h1200-l90-rj", url)  # force JPEG: mutagen skips WebP
    if "/vi_webp/" in url or re.match(r"^https?://i\d?\.ytimg\.com/", url):
        url = url.replace("/vi_webp/", "/vi/").replace(".webp", ".jpg")
        if re.match(r"^https?://i\d?\.ytimg\.com/vi/[^/?#]+/[^/?#.]+$", url):
            url += ".jpg"
    getter = requests.get if requests.get is not _DEFAULT_REQUESTS_GET else thread_session("covers", cookies=False).get
    try:
        r = getter(url, headers={"User-Agent": config.UA}, proxies=config.proxies(), timeout=(5, 15))
        try:
            return r.content if r.ok else None
        finally:
            close = getattr(r, "close", None)
            if callable(close):
                close()
    except requests.RequestException:
        return None


def _conn_db_key(db: sqlite3.Connection) -> tuple[Path, int, int] | None:
    from .store import _db_key
    try:
        rows = db.execute("PRAGMA database_list").fetchall()
    except sqlite3.Error:
        return None
    for row in rows:
        if row[1] == "main" and row[2]:
            return _db_key(Path(row[2]))
    return None


class Log:
    """SQLite record of every file written, so `undo` removes exactly what a job added."""

    FILE_COLS: ClassVar[dict[str, str]] = {"title": "TEXT", "artist": "TEXT", "album": "TEXT", "album_id": "TEXT", "cover": "TEXT"}
    JOB_COLS: ClassVar[dict[str, str]] = {"status": "TEXT", "label": "TEXT", "actor": "TEXT", "total": "INTEGER", "done": "INTEGER",
                "failed": "INTEGER", "error": "TEXT", "finished": "TEXT"}

    def __init__(self, path: Path | None = None, *, db: sqlite3.Connection | None = None, store=None):
        from .store import _db_key, connect
        self._store = store
        self._db: sqlite3.Connection | None = None
        if store is not None:
            self._owns_db = False
            db_path = None
            key = _conn_db_key(store.db)
        elif db is not None:
            self._db = db
            self._owns_db = False
            db_path = None
            key = _conn_db_key(db)
        else:
            db_path = (path or config.data_dir() / "tapedeck.db").resolve()
            self._db = connect(db_path, pooled=False)
            self._owns_db = True
            key = _db_key(db_path)
        if key is None or key not in _LOG_INITED:
            with _LOG_LOCK:
                if key is not None:
                    key = _conn_db_key(self.db) if db_path is None else _db_key(db_path)
                if key is None or key not in _LOG_INITED:
                    self._init_schema()
                    if key is not None:
                        final_key = _conn_db_key(self.db) if db_path is None else _db_key(db_path)
                        if final_key is not None:
                            _LOG_INITED.add(final_key)

    @property
    def db(self) -> sqlite3.Connection:
        if self._db is not None:
            return self._db
        if self._store is not None:
            return self._store.db
        raise sqlite3.ProgrammingError("Cannot operate on a closed database.")

    @db.setter
    def db(self, value: sqlite3.Connection) -> None:
        self._db = value

    def _init_schema(self) -> None:
        started_tx = False
        if not self.db.in_transaction:
            self.db.execute("BEGIN IMMEDIATE")
            started_tx = True
        try:
            self.db.execute("""CREATE TABLE IF NOT EXISTS files (job INTEGER, video_id TEXT, spotify_id TEXT,
                               path TEXT UNIQUE, created TEXT)""")
            self.db.execute("CREATE TABLE IF NOT EXISTS jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, created TEXT)")
            for table, cols in (("files", self.FILE_COLS), ("jobs", self.JOB_COLS)):  # phase-1 DBs lack these
                have = {r[1] for r in self.db.execute(f"PRAGMA table_info({table})")}
                for name, typ in cols.items():
                    if name not in have:
                        self.db.execute(f"ALTER TABLE {table} ADD COLUMN {name} {typ}")
            # phase-1 jobs: give them a status and real counts so the UI can show and undo them
            self.db.execute("""UPDATE jobs SET status='done',
                               done=(SELECT COUNT(*) FROM files WHERE files.job=jobs.id),
                               total=(SELECT COUNT(*) FROM files WHERE files.job=jobs.id), failed=0
                               WHERE status IS NULL""")
            # songs an agent asked for itself: never hidden from agents (hiding them would reveal a privacy rule)
            self.db.execute("CREATE TABLE IF NOT EXISTS asked (job INTEGER, video_id TEXT, UNIQUE(job, video_id))")
            # the same for other people here, in a table of its own: 0.6.0 takes everything in `asked` for the agent's
            self.db.execute("CREATE TABLE IF NOT EXISTS asked_people (job INTEGER, video_id TEXT, UNIQUE(job, video_id))")
            self.db.execute("CREATE INDEX IF NOT EXISTS files_vid ON files(video_id)")
            self.db.execute("CREATE INDEX IF NOT EXISTS files_job ON files(job)")
            if started_tx:
                self.db.commit()
        except BaseException:
            if started_tx and self.db.in_transaction:
                self.db.rollback()
            raise

    def close(self) -> None:
        if self._owns_db and self._db is not None:
            self._db.close()

    def ask(self, job: int, video_ids: list[str], actor: str = "agent") -> None:
        table = "asked" if actor == "agent" else "asked_people"
        self.db.executemany(f"INSERT OR IGNORE INTO {table} VALUES (?,?)", [(job, v) for v in video_ids if v])
        self.db.commit()

    def asked(self) -> set[str]:
        return {r[0] for r in self.db.execute("SELECT video_id FROM asked")}

    def asked_by(self, person: str) -> set[str]:
        return {r[0] for r in self.db.execute("SELECT a.video_id FROM asked_people a JOIN jobs j ON a.job=j.id WHERE j.actor=?", (person,))}

    def job(self, job: int) -> dict | None:
        row = self.db.execute("SELECT * FROM jobs WHERE id=?", (job,)).fetchone()
        return dict(row) if row else None

    def job_rows(self, job: int) -> list[dict]:
        return [dict(r) for r in self.db.execute(
            "SELECT video_id, title, artist, album, album_id FROM files WHERE job=?", (job,))]

    def new_job(self, label: str | None = None, actor: str = "owner", status: str = "running") -> int:
        """Monotonic ids (AUTOINCREMENT never reuses), so `undo N` always means one job."""
        cur = self.db.execute("INSERT INTO jobs (created, label, actor, status, total, done, failed) VALUES (?,?,?,?,0,0,0)",
                              (datetime.now(UTC).isoformat(), label, actor, status))
        self.db.commit()
        return cur.lastrowid

    def update_job(self, job: int, **fields) -> None:
        bad = set(fields) - set(self.JOB_COLS)
        if bad:
            raise ValueError(f"unknown job fields {bad}")
        if fields.get("status") in ("done", "failed"):
            fields["finished"] = datetime.now(UTC).isoformat()
        sets = ", ".join(f"{k}=?" for k in fields)
        self.db.execute(f"UPDATE jobs SET {sets} WHERE id=?", (*fields.values(), job))
        self.db.commit()

    def jobs(self, n: int | None = 20) -> list[dict]:
        """`added`: the files a job made, which are what undo deletes. `done` also counts songs that were there already."""
        return [dict(r) for r in self.db.execute("""SELECT *, (SELECT COUNT(*) FROM files WHERE job=jobs.id) AS added
                                                    FROM jobs ORDER BY id DESC LIMIT ?""", (-1 if n is None else n,))]

    def owned(self) -> set[str]:
        return {r[0] for r in self.db.execute("SELECT video_id FROM files WHERE video_id IS NOT NULL")}

    def files(self, n: int | None = 200) -> list[dict]:
        """`actor` is whose download brought the song (the first version named no one)."""
        rows = [dict(r) for r in self.db.execute("""SELECT f.*, COALESCE(j.actor, 'owner') AS actor FROM files f
                LEFT JOIN jobs j ON f.job=j.id ORDER BY f.created DESC LIMIT ?""", (-1 if n is None else n,))]
        for r in rows:  # phase-1 rows have only a path: Artist/Album/NN Title.m4a
            p = Path(r["path"])
            r["title"] = r.get("title") or re.sub(r"^\d{2} ", "", p.stem)
            r["artist"] = r.get("artist") or p.parent.parent.name
            r["album"] = r.get("album") or p.parent.name
        return rows

    def have(self, video_id: str) -> Path | None:
        """The newest copy that is still there: a song can have one in an earlier music folder too."""
        rows = self.db.execute("SELECT path FROM files WHERE video_id=? ORDER BY rowid DESC", (video_id,)).fetchall()
        return next((Path(r[0]) for r in rows if os.path.exists(r[0])), None)  # Path.exists raises for a folder we can't open

    def add(self, job: int | None, video_id: str, spotify_id: str | None, path: Path, meta: dict | None = None) -> None:
        m = meta or {}
        copies = self.db.execute("SELECT path FROM files WHERE video_id=?", (video_id,)).fetchall()
        self.db.executemany("DELETE FROM files WHERE path=?",  # this file takes the place of a lost one
                            [(r[0],) for r in copies if not os.path.exists(r[0])])
        self.db.execute("""INSERT OR REPLACE INTO files (job, video_id, spotify_id, path, created, title, artist, album,
                           album_id, cover) VALUES (?,?,?,?,?,?,?,?,?,?)""",
                        (job, video_id, spotify_id, str(path), datetime.now(UTC).isoformat(), m.get("title"),
                         m.get("artist"), m.get("album"), m.get("album_id"), m.get("cover")))
        self.db.commit()

    def moved(self, video_id: str, path: Path) -> bool:
        """The file recorded for this song is at `path` now. It still belongs to the job that made it. False when none is."""
        cur = self.db.execute("UPDATE OR REPLACE files SET path=? WHERE rowid=(SELECT MAX(rowid) FROM files WHERE video_id=?)",
                              (str(path), video_id))
        self.db.commit()
        return cur.rowcount > 0

    def job_files(self, job: int) -> list[Path]:
        return [Path(r[0]) for r in self.db.execute("SELECT path FROM files WHERE job=?", (job,))]

    def forget_job(self, job: int, keep: list[Path] | tuple = ()) -> None:
        """It is undone, but for the files in `keep`: with those it can be undone again."""
        self.db.execute(f"DELETE FROM files WHERE job=? AND path NOT IN ({','.join('?' * len(keep))})", (job, *map(str, keep)))
        if not keep:
            self.db.execute("UPDATE jobs SET status='undone' WHERE id=?", (job,))
        self.db.commit()

    def recent(self, n: int = 10) -> list[tuple]:
        return self.db.execute("SELECT job, path, created FROM files ORDER BY created DESC LIMIT ?", (n,)).fetchall()

    def count(self) -> int:
        return self.db.execute("SELECT COUNT(*) FROM files").fetchone()[0]

    def paths(self) -> list[str]:
        return [r[0] for r in self.db.execute("SELECT path FROM files")]

    def busy(self, since: float) -> dict:
        """Downloads running and waiting now, and how many failed after `since`."""
        after = datetime.fromtimestamp(since, UTC).isoformat()
        r = self.db.execute("SELECT SUM(status='running'), SUM(status='queued'), SUM(status='failed' AND finished>=?)"
                            " FROM jobs", (after,)).fetchone()
        return {"running": r[0] or 0, "queued": r[1] or 0, "failed_day": r[2] or 0}

    def counts_by_actor(self) -> dict[str, int]:
        """Songs in the library per person (or "agent") whose downloads added them."""
        return {r[0]: r[1] for r in self.db.execute(
            "SELECT COALESCE(j.actor, 'owner'), COUNT(*) FROM files f JOIN jobs j ON f.job=j.id GROUP BY 1")}

    def count_for(self, actor: str) -> int:
        return self.db.execute(
            "SELECT COUNT(*) FROM files f JOIN jobs j ON f.job=j.id WHERE j.actor=?",
            (actor,),
        ).fetchone()[0]


def download(meta: dict, video_id: str, root: Path) -> tuple[Path, bool]:
    """meta: title, artist, album, album_artist, track, total, year, cover_url, comment.
    Returns (path, created). created=False means the library already had that file; it is left untouched."""
    meta = {**meta}
    pre_artist = meta.get("album_artist") or meta.get("artist")
    if meta.get("title") and meta.get("album") and pre_artist:
        early_dest = _place(target_path(root, pre_artist, meta["album"], meta.get("track"), meta["title"]), video_id)
        if early_dest.exists():
            return early_dest, False
    with tempfile.TemporaryDirectory(prefix="tapedeck-") as tmp:
        src, info = fetch_audio(video_id, Path(tmp))
        meta["title"] = meta.get("title") or info.get("title") or video_id
        meta["album"] = meta.get("album") or info.get("album") or "Singles"
        meta["artist"] = meta.get("artist") or info.get("artist") or info.get("uploader")
        meta["album_artist"] = meta.get("album_artist") or meta["artist"]
        meta["year"] = meta.get("year") or info.get("release_year")
        dest = _place(target_path(root, meta["album_artist"], meta["album"], meta.get("track"), meta["title"]), video_id)
        if dest.exists():
            return dest, False
        tag(src, meta, fetch_cover(meta.get("cover_url") or info.get("thumbnail")))
        dest.parent.mkdir(parents=True, exist_ok=True)
        part = dest.parent / f".{os.getpid()}.{threading.get_ident()}.part"  # short: Windows limits the whole path
        try:
            try:
                os.replace(src, part)
            except OSError as e:
                if e.errno != errno.EXDEV:
                    raise
                with open(src, "rb") as rf, open(part, "wb") as wf:
                    shutil.copyfileobj(rf, wf)
                    wf.flush()
                    os.fsync(wf.fileno())
            else:
                with open(part, "r+b") as wf:
                    os.fsync(wf.fileno())
            try:
                os.link(part, dest)
            except FileExistsError:
                return dest, False
            except OSError as e:
                if e.errno not in (errno.EPERM, errno.EOPNOTSUPP, errno.ENOTSUP, errno.EINVAL, errno.EXDEV, errno.EMLINK):
                    raise
                if dest.exists():
                    return dest, False
                os.replace(part, dest)
            return dest, True
        finally:
            part.unlink(missing_ok=True)

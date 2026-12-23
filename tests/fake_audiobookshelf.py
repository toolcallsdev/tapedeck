"""A small Audiobookshelf over real HTTP. It answers as version 3.0.1 did when it was recorded (2026-12-23), in the parts
Tapedeck uses: tokens that end, refresh tokens that work once, play sessions that live in its memory, and parts of files."""
import json
import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

ALICE, WAR, EPUB, GONE, SHOW, EMPTY, FIRST, SECOND = (f"{n:08d}-0000-4000-8000-00000000000{n}" for n in range(1, 9))
PW = "book-password"


def item(id_, title, author, files, chapters=(), **more):
    at, tracks = 0.0, []
    for n, (ino, seconds, data) in enumerate(files):
        tracks.append({"index": n + 1, "ino": ino, "startOffset": at, "duration": seconds, "mimeType": "audio/mpeg", "data": data})
        at += seconds
    return {"id": id_, "updatedAt": 1798009753153, "isMissing": False, **more, "mediaType": "book", "media": {
        "coverPath": f"/books/{title}/cover.jpg", "duration": at, "numTracks": len(tracks), "tracks": tracks, "chapters": list(chapters),
        "metadata": {"title": title, "authorName": author, "narratorName": "", "seriesName": "", "publishedYear": None, "descriptionPlain": None}}}


def show(id_, title, author, episodes, about=None):
    """episodes: [(id, title, day, ino, seconds, data)]"""
    return {"id": id_, "updatedAt": 1798011587747, "isMissing": False, "mediaType": "podcast", "media": {
        "coverPath": None, "numEpisodes": len(episodes), "metadata": {"title": title, "author": author, "description": about},
        "episodes": [{"id": e, "title": t, "publishedAt": day * 86400000, "chapters": [], "description": "<p>Hello &amp; welcome</p>",
                      "audioFile": {"ino": ino, "duration": secs, "data": data}} for e, t, day, ino, secs, data in episodes]}}


class FakeAudiobookshelf:
    def __init__(self):
        self.items = [
            item(ALICE, "Alice", "Lewis Carroll", [("11", 60.0, b"A" * 1000), ("12", 75.0, b"B" * 2000)],
                 [{"id": 0, "start": 0, "end": 60.0, "title": "Down"}, {"id": 1, "start": 60.0, "end": 135.0, "title": "Pool"}]),
            item(WAR, "war of the Worlds", "H. G. Wells", [("21", 40.0, b"W" * 500)]),
            item(EPUB, "Frankenstein", "Mary Shelley", []),
            item(GONE, "Deleted", "Nobody", [("41", 10.0, b"x")], isMissing=True)]
        self.shows = [show(SHOW, "Night Signals", "Ada Moreno", [(FIRST, "The first broadcast", 20000, "51", 90.0, b"F" * 900), (SECOND, "Static", 20010, "52", 120.0, b"S" * 1200)],
                           "<p>Radio at night.</p><p>With <b>Ada</b></p><script>x</script>"),
                      show(EMPTY, "Nothing downloaded", None, [])]
        self.users = {"sara": PW, "ali": PW}
        self.places: dict[str, dict] = {"sara": {}, "ali": {}}
        self.access: dict[str, str] = {}
        self.refresh: dict[str, str] = {}
        self.sessions: dict[str, dict] = {}
        self.n = 0
        self.listened = {"sara": 0.0, "ali": 0.0}
        self.app, self.old, self.redirect, self.cover_type, self.auth = "audiobookshelf", False, None, "image/jpeg", ["local"]
        self.seen: list[tuple[str, str]] = []  # (method, path)
        self.lock = threading.Lock()
        fake = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def reply(self, code, data=b"", kind="application/json", **headers):
                raw = data if isinstance(data, bytes) else data.encode() if isinstance(data, str) else json.dumps(data).encode()
                self.send_response(code)
                for k, v in {"Content-Type": kind, "Content-Length": str(len(raw)), **headers}.items():
                    self.send_header(k.replace("_", "-"), v)
                self.end_headers()
                self.wfile.write(raw)

            def go(self):
                n = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(n)) if n else {}
                path = urlsplit(self.path).path
                with fake.lock:
                    fake.seen.append((self.command, path))
                    fake.answer(self, path, body)
            do_GET = do_POST = go

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()

    # ---- what a test does to it ----
    def end_tokens(self):
        """An hour goes by."""
        self.access.clear()

    def restart(self):
        """Its open play sessions are only in memory."""
        self.sessions.clear()

    def end_sign_ins(self):
        self.access.clear()
        self.refresh.clear()

    # ---- what it answers ----
    def _tokens(self, name):
        self.n += 1
        access, refresh = f"access-{self.n}", f"refresh-{self.n}"
        self.access[access] = self.refresh[refresh] = name
        return {"user": {"username": name, "accessToken": access, "refreshToken": refresh}}

    def answer(self, h, path, body):
        if self.redirect:
            return h.reply(301, Location=self.redirect)
        if path == "/status":
            return h.reply(200, {"app": self.app, "serverVersion": "3.0.1", "isInit": True, "authMethods": self.auth})
        if path == "/login":
            if self.users.get(body.get("username")) != body.get("password"):
                return h.reply(401, "Unauthorized", "text/plain")
            return h.reply(200, {"user": {"username": body["username"], "token": "forever"}} if self.old else self._tokens(body["username"]))
        if path in ("/auth/refresh", "/logout"):
            name = self.refresh.pop(h.headers.get("x-refresh-token"), None)  # it works once
            if path == "/logout":
                return h.reply(200, {})
            return h.reply(200, self._tokens(name)) if name else h.reply(401, {"error": "Invalid refresh token"})
        me = self.access.get((h.headers.get("Authorization") or "").removeprefix("Bearer "))
        if not me:
            return h.reply(401, "Unauthorized", "text/plain")
        if path == "/api/me":
            return h.reply(200, {"username": me, "mediaProgress": list(self.places[me].values())})
        if path == "/api/libraries":
            return h.reply(200, {"libraries": [{"id": "lib-1", "mediaType": "book"}, {"id": "pods", "mediaType": "podcast"}]})
        if path == "/api/libraries/pods/items":
            return h.reply(200, {"results": [{**i, "media": {k: v for k, v in i["media"].items() if k != "episodes"}} for i in self.shows]})
        if path == "/api/me/items-in-progress":
            going = [p for p in self.places[me].values() if p["episodeId"] and not p["isFinished"]]
            return h.reply(200, {"libraryItems": [{**self._bare(self.shows[0]), "recentEpisode": next(e for e in self._bare(self.shows[0])["media"]["episodes"] if e["id"] == p["episodeId"])}
                                                  for p in going]})
        if path == "/api/libraries/lib-1/items":
            return h.reply(200, {"results": [{**i, "media": {k: v for k, v in i["media"].items() if k not in ("tracks", "chapters")}} for i in self.items]})
        if m := re.fullmatch(r"/api/session/([\w-]+)/sync", path):
            return self._sync(h, me, self.sessions.get(m[1]), body)
        m = re.fullmatch(r"/api/items/([\w-]+)(?:/(cover|file/(\w+)|play(?:/([\w-]+))?))?", path)
        found = m and next((i for i in self.items + self.shows if i["id"] == m[1]), None)
        if not found:
            return h.reply(404, "Not Found", "text/plain")
        if m[2] == "cover":
            return h.reply(200, b"\xff\xd8picture", self.cover_type)
        if m[2] and m[2].startswith("play"):
            self.n += 1
            self.sessions[f"session-{self.n}"] = {"item": found, "episode": m[4], "device": body["deviceInfo"]["clientName"]}
            return h.reply(200, {"id": f"session-{self.n}"})
        if m[3]:
            files = found["media"].get("tracks") or [e["audioFile"] for e in found["media"].get("episodes") or []]
            return self._file(h, next((f["data"] for f in files if f["ino"] == m[3]), None))
        episode = parse_qs(urlsplit(h.path).query).get("episode", [None])[0]
        return h.reply(200, {**self._bare(found), "id": found.get("wire_id", found["id"]), "userMediaProgress": self.places[me].get((m[1], episode))})

    @staticmethod
    def _bare(item):
        """As it goes over the wire: without the sound."""
        return json.loads(json.dumps(item, default=lambda _: None))

    def _sync(self, h, me, session, body):
        if not session:
            return h.reply(404, "Not Found", "text/plain")
        book, episode = session["item"], session["episode"]
        whole = next(e["audioFile"]["duration"] for e in book["media"]["episodes"] if e["id"] == episode) if episode else book["media"]["duration"]
        self.n += 1
        self.listened[me] += body["timeListened"]
        self.places[me][book["id"], episode] = {"libraryItemId": book["id"], "episodeId": episode, "currentTime": body["currentTime"],
                                       "isFinished": whole - body["currentTime"] < 10, "lastUpdate": 1798009000000 + self.n}
        return h.reply(200, "OK", "text/plain")

    def _file(self, h, data):
        if data is None:
            return h.reply(404, "Not Found", "text/plain")
        part = re.fullmatch(r"bytes=(\d+)-(\d*)", h.headers.get("Range") or "")
        if not part:
            return h.reply(200, data, "audio/mpeg")
        a, b = int(part[1]), min(int(part[2] or len(data) - 1), len(data) - 1)
        if a >= len(data):
            return h.reply(416, "<html>no</html>", "text/html", Content_Range=f"bytes */{len(data)}")
        return h.reply(206, data[a:b + 1], "audio/mpeg", Content_Range=f"bytes {a}-{b}/{len(data)}")

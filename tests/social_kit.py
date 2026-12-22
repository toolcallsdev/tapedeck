"""Shared by the social tests: a server with an owner and two people, a clock the test moves, and small helpers."""
from starlette.testclient import TestClient

from tapedeck.server import create_app
from tapedeck.social import Social
from tapedeck.store import Store

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"


class Clock:
    def __init__(self, at=1_800_000_000.0):
        self.at = at

    def __call__(self):
        return self.at

    def tick(self, seconds):
        self.at += seconds


class Person:
    """One signed-in account, speaking HTTP. `ok` calls must answer 2xx and hand back the JSON."""

    def __init__(self, client, token, before=lambda: None):
        self.client, self.headers, self.before = client, {"Authorization": f"Bearer {token}"}, before

    def __call__(self, method, path, body=None):
        self.before()
        return self.client.request(method, path, headers=self.headers, **({} if body is None else {"json": body}))

    def ok(self, method, path, body=None):
        r = self(method, path, body)
        assert r.status_code < 300, f"{method} {path}: {r.status_code} {r.text}"
        return r.json()

    def refused(self, method, path, body=None):
        r = self(method, path, body)
        assert r.status_code >= 400, f"{method} {path} should be refused: {r.status_code} {r.text}"
        return r.status_code, r.json()["error"]


class World:
    """`before` runs ahead of every request (tests with two servers switch data folders there)."""

    def __init__(self, wire=None, clock=None, before=lambda: None):
        self.clock, self.before = clock or Clock(), before
        self.social = Social(now=self.clock, wire=wire)
        self.app = create_app({"owner": OWNER, "agent": AGENT}, prewarm=False, social=self.social)
        self.client = TestClient(self.app, client=("192.168.1.20", 50000))
        self.owner = Person(self.client, OWNER, before)
        self.agent = Person(self.client, AGENT, before)
        self.sara = Person(self.client, Store().add_account("sara"), before)
        self.omar = Person(self.client, Store().add_account("omar"), before)
        Store(account="sara").set_display_name("Sara")
        Store(account="omar").set_display_name("Omar")

    def app_state(self):
        return self.app.app.app.state  # inside Auth and the gzip wrapper

    def tend(self):
        """What the server does by itself every second."""
        self.before()
        self.social.tend()


def song(letter, title=None, artist=None, duration=200):
    return {"video_id": letter * 11, "title": title or f"Song {letter.upper()}", "artists": [artist or f"Artist {letter.upper()}"],
            "album": None, "cover": f"https://lh3.googleusercontent.com/{letter}", "duration": duration, "kind": "song"}


def now(s, position=0, paused=False):
    return {"now": {"video_id": s["video_id"], "title": s["title"], "artist": s["artists"][0], "album": s["album"],
                    "cover": s["cover"], "position_ms": position * 1000, "duration_ms": s["duration"] * 1000, "paused": paused}}

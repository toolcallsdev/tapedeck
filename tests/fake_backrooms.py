"""An in-memory Backrooms shared by several servers, with the methods of tapedeck.social.wire.HttpWire. What it answers
follows the Backrooms routes (branch feat/tapedeck-social); tests/test_social_wire.py replays their recorded answers."""
import datetime
import json

from tapedeck.social.wire import Gone, NoAnswer, NotLinked, Unsupported


class FakeBackrooms:
    def __init__(self, clock):
        self.clock, self.down, self.old = clock, False, False
        self.playing: dict[str, dict] = {}  # username -> activity
        self.last: dict[str, dict] = {}
        self.friends_of: dict[str, set[str]] = {}
        self.shares: dict[str, dict] = {}
        self.jams: dict[str, dict] = {}
        self.made = 0

    def befriend(self, a, b):
        self.friends_of.setdefault(a, set()).add(b)
        self.friends_of.setdefault(b, set()).add(a)

    def listens(self, username, item, title, artist, position_ms=0, duration_ms=200000, paused=False, along=False):
        self.playing[username] = {"appSlug": "tapedeck", "kind": "listening", "itemId": item, "title": title, "subtitle": artist,
                                  "detail": None, "positionMs": position_ms, "durationMs": duration_ms, "paused": paused,
                                  "allowListenAlong": along, "sessionId": f"session-{username}", "updatedAt": datetime.datetime.fromtimestamp(self.clock(), datetime.UTC).isoformat()}

    def code(self, n):
        self.made += 1
        return f"{'CODE' + str(self.made):Z<{n}}"

    def wire(self, username):
        return FakeWire(self, username)


class FakeWire:
    def __init__(self, room, username):
        self.room, self.username, self.marker = room, username, "first link"

    def _up(self):
        if not self.username:
            raise NotLinked
        if self.room.old:
            raise Unsupported
        if self.room.down:
            raise NoAnswer

    def friends(self):
        self._up()
        r = self.room
        return {"serverNowMs": r.clock() * 1000, "friends": [
            {"username": u, "activity": r.playing.get(u), "last": r.last.get(u)} for u in sorted(r.friends_of.get(self.username, ()))]}

    def ticket(self, username, session):
        self._up()
        a = self.room.playing.get(username)
        if not a or not a["allowListenAlong"] or a["sessionId"] != session:
            raise PermissionError("The Backrooms says you can't open this")
        return {"token": "ticket", "origin": "https://thebackrooms.app"}

    def put_share(self, ref, title, songs, friends):
        self._up()
        if friends is not None:
            friends = [f for f in friends if f in self.room.friends_of.get(self.username, ())]
            if not friends:
                raise PermissionError("The Backrooms says you can't open this")
        old = next((c for c, s in self.room.shares.items() if (s["from"], s["ref"]) == (self.username, ref)), None)
        code = old or self.room.code(22)
        self.room.shares[code] = json.loads(json.dumps({"from": self.username, "ref": ref, "title": title, "songs": songs, "friends": friends}))
        return {"code": code, "url": f"https://thebackrooms.app/listen/playlist/{code}", "friends": friends}

    def drop_share(self, ref):
        self._up()
        self.room.shares = {c: s for c, s in self.room.shares.items() if (s["from"], s["ref"]) != (self.username, ref)}

    def shares(self):
        self._up()
        return [{"code": c, "title": s["title"], "from": s["from"], "count": len(s["songs"]), "cover": s["songs"][0]["itemId"] if s["songs"] else None}
                for c, s in self.room.shares.items() if self.username in (s["friends"] or ())]

    def share(self, code):
        self._up()
        s = self.room.shares.get(code)
        if not s or (s["friends"] is not None and self.username not in (*s["friends"], s["from"])):
            raise Gone
        return {"title": s["title"], "from": s["from"], "songs": s["songs"]}

    def open_jam(self, state, code=None):
        self._up()
        code = code or self.room.code(12)
        now = self.room.clock()
        self.room.jams[code] = {"host": self.username, "state": state, "at": now, "seen": now, "actions": [], "people": {}}
        return {"code": code, "url": f"https://thebackrooms.app/listen/jam/{code}"}

    def _jam(self, code):
        self._up()
        if code not in self.room.jams:
            raise Gone
        return self.room.jams[code]

    def sync_jam(self, code, state, after):
        j, now = self._jam(code), self.room.clock()
        j["seen"] = now
        if state:
            j.update(state=json.loads(json.dumps(state)), at=now)
        return {"actions": [a for a in j["actions"] if a["seq"] > after],
                "people": [u for u, seen in j["people"].items() if now - seen < 30]}

    def read_jam(self, code, rev):
        j, now = self._jam(code), self.room.clock()
        j["people"][self.username] = now
        return {"state": None if j["state"]["rev"] == rev else j["state"], "ageMs": (now - j["at"]) * 1000, "hostAgeMs": (now - j["seen"]) * 1000}

    def send_jam(self, code, action):
        j = self._jam(code)
        j["actions"].append({"seq": len(j["actions"]) + 1, "username": self.username, "action": json.loads(json.dumps(action))})

    def close_jam(self, code):
        self._jam(code)
        del self.room.jams[code]

"""Running the server for other people: who has access, what the server is doing, who is listening.

`Admin` is the only way in. It is built from the signed-in caller and refuses anyone who isn't the owner or an admin,
so no route can forget the check. Who may do what to whom is decided in one place, `_can`: you act only on accounts
below your own rank, and give only a role below your own.
"""
import importlib.metadata
import logging
import math
import os
import platform
import re
import shlex
import sys
from datetime import datetime
from functools import cached_property
from pathlib import Path, PurePath

from . import __version__, avatar, live, navidrome, sealed
from .models import UNTITLED
from .privacy import Filter
from .service import BadRequest, Deck, NotFound, clamp
from .settings import ServerSettings, check_may
from .store import MAY, OWNER, ROLES, Store, clean_display_name

logger = logging.getLogger("tapedeck")

RANK = {"person": 0, "admin": 1, "owner": 2}

_SERVICES = {"spotify": "Spotify", "apple": "Apple Music", "youtube": "YouTube Music"}
_BROWSERS = (("Edg", "Edge"), ("OPR", "Opera"), ("Firefox", "Firefox"), ("FxiOS", "Firefox"), ("CriOS", "Chrome"),
             ("Chrome", "Chrome"), ("Safari", "Safari"))
_SYSTEMS = (("iPhone", "iPhone"), ("iPad", "iPad"), ("Android", "Android"), ("CrOS", "Chromebook"),
            ("Windows", "Windows"), ("Macintosh", "Mac"), ("(Mac", "Mac"), ("Linux", "Linux"))


def iphone_app(ua: str) -> bool:
    """The iPhone app sets no User-Agent: iOS sends "Tapedeck/<build> CFNetwork/<version> Darwin/<version>" for it."""
    return ua.startswith("Tapedeck/") and " CFNetwork/" in ua


def device_name(ua: str) -> str | None:
    """"Safari on iPhone", "Tapedeck on Mac": a User-Agent as a person would say it. None when it says nothing."""
    app = "Tapedeck" if ua.startswith("Tapedeck/") else next((n for k, n in _BROWSERS if k in ua), None)
    system = "iPhone" if iphone_app(ua) else next((n for k, n in _SYSTEMS if k in ua), None)
    if app and system:
        return f"{app} on {system}"
    if app or system:
        return app or system
    m = re.match(r"[A-Za-z][\w.-]{1,29}", ua)
    return m[0] if m else None


def password_command(account: str) -> str:
    """What sets someone's own password, for a terminal on this computer. The desktop app keeps its server in a folder of its
    own (with a RUNTIME.json) and puts no `tapedeck` on the PATH, so there it is that folder's Python."""
    args = ["account", "password", account]
    if not Path(sys.prefix, "RUNTIME.json").is_file():
        return shlex.join(["tapedeck", *args])
    args = [sys.executable, "-I", "-c", "from tapedeck.cli import main; main()", *args]
    if sys.platform != "win32":
        return shlex.join(args)
    # The server runs as pythonw, which can't ask anything. In this form it works in PowerShell and in the old Command Prompt.
    args[0] = args[0].replace("pythonw.exe", "python.exe")
    return 'powershell -Command "& ' + " ".join("'" + a.replace("'", "''") + "'" for a in args) + '"'


class Admin:
    """What the owner or an admin can see and do. Raises PermissionError for everyone else."""

    def __init__(self, deck: Deck, server: live.Live, token: str = ""):
        self.role = deck.store.role(deck.account) if deck.scope == "owner" else "agent"
        if RANK.get(self.role, -1) < RANK["admin"]:
            raise PermissionError("Only an admin of this server can do that")
        self.deck, self.store, self.account = deck, deck.store, deck.account
        self._live, self._token = server, token

    # ---- people --------------------------------------------------------------------------------
    def _can(self, user: dict) -> dict[str, bool]:
        below, me = RANK[user["role"]] < RANK[self.role], user["account"] == self.account
        return {"edit": below or me, "password": below, "role": below and self.role == "owner", "disable": below,
                "delete": below, "sessions": below or me}

    def users(self) -> list[dict]:
        saved = self.deck.log.counts_by_actor()
        out = [{**u, "avatar": avatar.url(u["account"], u["avatar_version"]), "you": u["account"] == self.account, "downloads": saved.get(u["account"], 0),
                "can": self._can(u)} for u in self.store.people()]
        for u in out:
            del u["avatar_version"]
            if u["you"]:
                u["password_command"] = password_command(u["account"])
        return sorted(out, key=lambda u: (-RANK[u["role"]], u["display_name"].lower(), u["account"]))

    def create(self, data: dict) -> dict:
        role = data.get("role", "person")
        self._may_give(role)
        name = data.get("display_name")
        account = self.store.create_person(
            data.get("username"), data.get("password"), role, None if name is None else clean_display_name(name))
        self._note("created", account)
        return self.user(account)

    def update(self, account: str, data: dict) -> dict:
        """Any of username, display_name, role, disabled and may: all of it, or on any refusal none of it."""
        wants = {"username": "edit", "display_name": "edit", "role": "role", "disabled": "disable", "may": "disable"}
        if not data or set(data) - set(wants):
            raise ValueError(f"send one or more of {', '.join(wants)}")
        was = self._target(account, *(wants[field] for field in data))
        change = dict(data)
        if "display_name" in change:
            change["display_name"] = clean_display_name(change["display_name"])
        if "role" in change:
            self._may_give(change["role"])
        if not isinstance(change.get("username", ""), str):
            raise BadRequest("username must be text")
        if not isinstance(change.get("disabled", False), bool):
            raise BadRequest("disabled must be true or false")
        if "may" in change:
            check_may(change["may"], (True, False, None))
        self.store.update_person(account, **change)
        if change.get("disabled"):
            self._live.forget(account)
            self._signed_out(account)
        user = self.user(account)
        if user["username"] != was["username"]:
            self._note("renamed", account, user["username"])
        if user["display_name"] != was["display_name"]:
            self._note("display_name", account, user["display_name"])
        if user["role"] != was["role"]:
            self._note("role", account, user["role"])
        if user["disabled"] != was["disabled"]:
            self._note("disabled" if user["disabled"] else "enabled", account)
        for what, answer in user["may_set"].items():
            if answer != was["may_set"][what]:
                self._note("may", account, f"{what}:{'follow' if answer is None else 'yes' if answer else 'no'}")
        return user

    def _note(self, what: str, account: str | None = None, detail: str | None = None) -> None:
        self.store.note(what, account, self.account, detail)

    def set_password(self, account: str, data: dict) -> dict:
        self._target(account, "password")
        n = self.store.reset_password(account, data.get("password"), forget_history=data.get("forget_history") is True)
        self._live.forget(account)
        self.deck.runtime.feeds.forget(account)
        self._note("password", account)
        return {"ok": True, "signed_out": n}

    def delete(self, account: str) -> dict:
        name = self._target(account, "delete")["display_name"]
        self.store.delete_account(account)
        self._note("deleted", detail=name)
        self._live.forget(account)
        self.deck.runtime.feeds.forget(account)
        return {"ok": True}

    def remove_avatar(self, account: str) -> dict:
        self._target(account, "edit")
        Store(account=account).set_avatar(None)
        self._note("picture", account)
        return self.user(account)

    def sessions(self, account: str) -> list[dict]:
        self._target(account, "sessions")
        return self.store.sessions(account, self._token)

    def end_sessions(self, account: str, sid: str | None = None) -> dict:
        """Sign out one device, or all of them (on yourself: all but the one you are using)."""
        user = self._target(account, "sessions")
        if sid is None:
            n = self.store.sign_out(account, keep=self._token if user["you"] else None)
            self._live.forget(account, keep=Store.session_key(self._token) if user["you"] else None)
            self._signed_out(account)
            self._note("signed_out", account)
            return {"signed_out": n}
        device = self.store.end_session_id(account, sid)
        if not device:
            raise NotFound("That device is already signed out")
        self._live.forget_device(sid)
        self._signed_out(account)
        self._note("signed_out", account, device)
        return {"signed_out": 1}

    def _signed_out(self, account: str) -> None:
        sealed.signed_out(Store(account=account), self.deck.runtime.feeds)

    def _may_give(self, role) -> None:
        if role not in ROLES:
            raise ValueError(f"role must be one of {', '.join(ROLES)}")
        if RANK[role] >= RANK[self.role]:
            raise PermissionError("Only the owner can make someone an admin")

    def _target(self, account: str, *powers: str) -> dict:
        """The account an action is aimed at, once everything it needs is allowed."""
        user = self.user(account)
        if not all(user["can"][p] for p in powers):
            raise PermissionError("You can't do that to your own account here" if user["you"]
                                  else "You can only manage accounts below your own role")
        return user

    def user(self, account: str) -> dict:
        found = next((u for u in self.users() if u["account"] == account), None)
        if not found:
            raise NotFound("There is no such account")
        return found

    # ---- settings ------------------------------------------------------------------------------
    @cached_property
    def _settings(self) -> ServerSettings:
        return ServerSettings(self.store, owner=self.role == OWNER)

    def settings(self) -> dict:
        return self._settings.view()

    def change_settings(self, data: dict) -> dict:
        """Any of the settings: all of it, or on any refusal none of it. Works at once."""
        said = self._settings.change(data)
        if said and {"library", "navidrome"} & set(data):
            self._live.look_again()
        for change in said:
            self._note("settings", detail=change)
        return self.settings()

    def test_navidrome(self, data: dict) -> dict:
        return self._settings.test_navidrome(data)

    # ---- the server ----------------------------------------------------------------------------
    @cached_property
    def _faces(self) -> dict[str, dict]:
        return {n: {"account": n, "display_name": f["display_name"], "avatar": avatar.url(n, f["avatar_version"])}
                for n, f in self.store.faces().items()}

    @cached_property
    def _owners_rules(self) -> Filter | None:
        """The owner's privacy rules, when they apply to the one asking: they hide a song from everyone but the owner."""
        rules = [] if self.role == OWNER else Store(account=OWNER).rules()
        return Filter("agent", rules) if rules else None

    def _hidden(self, account: str, song: dict) -> bool:
        return bool(account == OWNER and self._owners_rules and self._owners_rules.is_private_meta(
            song.get("video_id"), song.get("artists"), [song["artist_id"]] if song.get("artist_id") else None,
            song.get("album"), song.get("album_id")))

    def now_playing(self) -> list[dict]:
        out = []
        for p in self._live.playing():
            encrypted = Store(account=p["account"]).encrypted
            private = encrypted or self._hidden(p["account"], p["track"])
            if face := self._faces.get(p["account"]):
                out.append({"user": {**face, "history_encrypted": encrypted}, "device": p["device"], "started": p["started"],
                            "private": private, "track": None if private else p["track"]})
        return out

    def overview(self) -> dict:
        """The dashboard in one answer. Slow things are looked up in the background and waited for only briefly."""
        now = live.now()
        disks = self._live.disks.get(wait=1)[0] or {"library_path": os.environ.get("TAPEDECK_LIBRARY") or None,
                                                    "library_disk": None, "data_disk": None, "same_disk": False}
        folder, measured, measuring = self._live.folder.get()
        nd = {"reachable": None, "version": None, "scanning": None, "songs": None, "last_scan": None, "error": None}
        if configured := navidrome.configured():
            nd = self._live.navidrome.get(wait=1)[0] or nd
        folders = [PurePath(p).parent for p in self.deck.log.paths()]  # <music>/Album artist/Album/Song.m4a
        totals, busy = self.store.totals(now), self.deck.log.busy(now - 86400)
        busy["running"] += totals.pop("importing")
        health = self.deck.runtime.streams.health_snapshot()
        return {
            "server": {"version": __version__, "yt_dlp": importlib.metadata.version("yt-dlp"),
                       "python": platform.python_version(),
                       "system": {"Darwin": "macOS"}.get(platform.system(), platform.system()),
                       "started": self._live.started, "uptime": max(0, int(now - self._live.started))},
            "storage": {**disks, "database_bytes": self.store.database_bytes(),
                        **(folder or {"library_bytes": None, "library_files": None, "missing": None}),
                        "measured": measured, "measuring": measuring},
            "counts": {"songs": len(folders), "albums": len(set(folders)), "artists": len({f.parent for f in folders}),
                       **totals},
            "navidrome": {"configured": configured, **nd},
            "youtube": {"reachable": health["youtube"], "checked": health["at"], "detail": health["detail"]},
            "jobs": busy,
            "now_playing": self.now_playing(),
            "activity": self.activity(limit=8)["activity"],
        }

    # ---- what happened -------------------------------------------------------------------------
    def _name(self, account: str | None) -> str:
        """How to name whoever did something: a person, "An agent", or an account that is gone ("sara (deleted)")."""
        if account == "agent":
            return "An agent"
        return self._faces[account]["display_name"] if account in self._faces else account or "Someone"

    def activity(self, kind: str = "all", limit=50, before: str | None = None) -> dict:
        """Plays, downloads, sign-ins and admin changes in one list, newest first, a page at a time.

        Entries are ordered by (time, source, id). `before` is that position of the last entry already seen, so
        several things in the same instant are never split wrongly between pages."""
        sources = {"plays": self._plays, "downloads": self._downloads, "people": self._changes}
        if kind != "all" and kind not in sources:
            raise ValueError(f"kind must be all, {', '.join(sources)}")
        limit = clamp(limit, 1, 100, 50)
        at = (math.inf, len(sources), 0)
        if before:
            m = re.fullmatch(r"(\d+(?:\.\d+)?)~(\d)~(\d{1,18})", before)
            if not m:
                raise ValueError("before must be the `next` of an earlier answer")
            at = (float(m[1]), int(m[2]), int(m[3]))
        found = []
        for rank, (name, read) in enumerate(sources.items()):
            if kind in ("all", name):
                top = 2 ** 62 if rank < at[1] else at[2] if rank == at[1] else 0  # ids below this, at that very time
                found += [((e["at"], rank, n), {**e, "kind": name}) for n, e in read(at[0], top, limit + 1)]
        found.sort(key=lambda f: f[0], reverse=True)
        page = found[:limit]
        after = f"{page[-1][0][0]!r}~{page[-1][0][1]}~{page[-1][0][2]}" if len(found) > limit else None
        return {"activity": [e for _, e in page], "next": after}

    def _entry(self, at: float, what: str, text: str, account: str | None, private=False, track=None) -> dict:
        return {"at": at, "what": what, "text": text, "user": self._faces.get(account), "private": private, "track": track}

    def _plays(self, ts: float, top: int, n: int):
        for r in self.store.plays_before(ts, top, n):
            t, who = r["track"], self._name(r["account"])
            private = self._hidden(r["account"], t)
            by = f" by {', '.join(t['artists'])}" if t["artists"] else ""
            text = f"{who} played a private song" if private else f"{who} played {t['title'] or 'a song'}{by}"
            yield r["id"], self._entry(r["ts"], "play", text, r["account"], private,
                                       None if private else {**t, "title": t["title"] or UNTITLED})

    def _downloads(self, ts: float, top: int, n: int):
        done = [(_when(j["finished"] or j["created"]), j["id"], j) for j in self._all_jobs()
                if j["status"] in ("done", "failed")]
        older = sorted((d for d in done if d[0] < ts or (d[0] == ts and d[1] < top)), key=lambda d: d[:2], reverse=True)
        for at, i, j in older[:n]:
            private, who = self._job_hidden(j), self._name(j["actor"])
            label = "something private" if private else j["label"] or "a song"
            failed = j["status"] == "failed"
            who = "an agent" if failed and j["actor"] == "agent" else who
            yield i, self._entry(at, "download_failed" if failed else "download", f"A download of {label} by {who} failed"
                                 if failed else f"{who} downloaded {label}", j["actor"], private)

    def _changes(self, ts: float, top: int, n: int):
        for r in self.store.notes_before(ts, top, n):
            who, by, more = self._name(r["account"]), self._name(r["actor"]), r["detail"]
            own = r["actor"] == r["account"]
            whose = "their own" if own else f"{who}'s"
            shown_as = "their own display name" if own else f"the display name of {r['account']}"  # `who` is the new one
            text = {
                "sign_in": f"{who} signed in" + (f" from {more}" if more else ""),
                "sign_in_failed": f"Wrong password for {who}",
                "sign_in_blocked": f"{who} tried to sign in, but the account is turned off",
                "display_name": f"{by} changed {shown_as} to {more}",
                "created": f"{by} added {who}",
                "renamed": f"{by} changed {whose} username to {more}",
                "role": f"{by} made {who} {'an admin' if more == 'admin' else 'a regular person'}",
                "disabled": f"{by} turned {who}'s account off",
                "enabled": f"{by} turned {who}'s account back on",
                "password": f"{by} gave {who} a new password",
                "picture": f"{by} removed {whose} picture",
                "signed_out": f"{by} signed out {more or 'their other devices'}" if own
                              else f"{by} signed {who} out {f'of {more}' if more else 'everywhere'}",
                "deleted": f"{by} deleted {more}",
                "scan": f"{by} started a library scan",
                "settings": f"{by} {more}",
                "may": _said_about(by, who, more) if r["what"] == "may" else "",
            }.get(r["what"], r["what"])
            yield r["id"], self._entry(r["ts"], r["what"], text, r["actor"] if r["what"] in ("scan", "settings") else r["account"])

    # ---- downloads and the library -------------------------------------------------------------
    def _all_jobs(self) -> list[dict]:
        return [{**j, "actor": j["actor"] or OWNER} for j in self.deck.log.jobs(None)]  # the first version named no one

    def _job_hidden(self, j: dict) -> bool:
        """A download by the owner, or by an agent for them, that their privacy rules keep from the one asking."""
        if j["actor"] not in (OWNER, "agent") or not self._owners_rules:
            return False
        return self._owners_rules.hides_download(j, self.deck.log.job_rows(j["id"]))

    def jobs(self, limit=50) -> list[dict]:
        """Everyone's downloads and library imports: what is unfinished first, then newest first."""
        limit = clamp(limit, 1, 200, 50)
        out = []
        for j in self._all_jobs():
            private = self._job_hidden(j)
            out.append({"kind": "download", "id": j["id"], "label": None if private else j["label"] or "Download",
                        "private": private, "status": j["status"], "total": j["total"] or 0, "done": j["done"] or 0,
                        "added": j["added"], "failed": j["failed"] or 0, "error": None if private else j["error"],
                        "created": _when(j["created"]), "finished": _when(j["finished"]) if j["finished"] else None,
                        "actor": j["actor"], "can_undo": bool(j["added"] and j["status"] in ("done", "failed")
                                                              and (self.role == OWNER or j["actor"] == self.account))})
        for i in self.store.all_imports(limit):
            running = i["state"] == "matching"
            out.append({"kind": "import", "id": i["id"], "label": f"Library from {_SERVICES.get(i['service'], i['service'])}",
                        "private": False, "status": "running" if running else i["state"], "total": i["total"],
                        "done": i["done"], "failed": 0, "error": i["error"], "created": i["created"],
                        "finished": None if running else i["updated"], "actor": i["account"], "can_undo": False})
        order = {"running": 0, "queued": 1}
        out.sort(key=lambda j: (order.get(j["status"], 2), -j["created"]))
        return [{**{k: v for k, v in j.items() if k != "actor"}, "by": self._name(j["actor"]),
                 "user": self._faces.get(j["actor"])} for j in out[:limit]]

    def scan(self) -> dict:
        """Ask Navidrome to look for new files, and measure the music folder again. Removes nothing."""
        state = "not_configured"
        if navidrome.configured():
            try:
                navidrome.scan()
                state = "started"
            except Exception:
                logger.warning("Navidrome refused a scan", exc_info=True)
                state = "failed"
            self._live.navidrome.get(fresh=True)
        self._note("scan")
        return {"navidrome": state, "measuring": self._live.folder.get(fresh=True)[2]}


def _said_about(by: str, who: str, decided: str) -> str:
    """"Ali stopped Sara from downloading music", from the "download:no" the log keeps."""
    what, _, answer = decided.partition(":")
    do, doing = MAY.get(what, (what, what))
    return {"yes": f"{by} lets {who} {do}", "no": f"{by} stopped {who} from {doing}"}.get(
        answer, f"{by} lets {who} follow the server's rule for {doing}")


def _when(iso: str) -> float:
    return datetime.fromisoformat(iso).timestamp()

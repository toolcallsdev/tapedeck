"""Friends, shared playlists and jams. `Social` holds what one server keeps in memory for them."""
import itertools
import logging
import threading
import time
from collections.abc import Callable

from .. import backrooms
from ..store import OWNER, upkeep_thread
from . import people
from .abroad import BackroomsFriends
from .jams import Jams
from .listening import Listening
from .sharing import Sharing
from .wire import HttpWire

logger = logging.getLogger("tapedeck")


class Social:
    def __init__(self, now: Callable[[], float] = time.time, wire=None):
        wire = wire or HttpWire()
        self.listening = Listening(now)
        self.sharing = Sharing(wire, now)
        self.jams = Jams(wire, now)
        self.abroad = BackroomsFriends(wire, now)

    def friends(self, account: str) -> dict:
        """Everyone whose listening this account may see, and why the list may be short."""
        people.check(account)
        link = backrooms.status(account)
        invites = self.jams.invites_from(account)
        # Only the owner's Backrooms link may live on a server; everyone else's stays in their own app.
        state, abroad = self.abroad.rows() if account == OWNER else ("in_app", [])
        rows = [{**f, "listen_along": False} for f in self.listening.friends(account)] + abroad
        return {"friends": sorted(({**f, "invite": invites.get(f["id"])} for f in rows), key=lambda f: (not f["playing"], -f["at"])),
                "sharing": {"server": self.listening.settings(account)["share_listening"],
                            "backrooms": link["connected"] and not link["paused"]},
                "people": len(people.others(account)), "backrooms": state}

    def follow(self, account: str, friend) -> dict:
        people.check(account)
        if account != OWNER or not isinstance(friend, str):
            raise LookupError("They are not listening to anything right now")
        return self.abroad.follow(friend)

    def tend(self) -> None:
        """What has to happen even when nobody asks."""
        self.jams.tend()
        self.sharing.tend()

    def start(self, stop: threading.Event) -> threading.Thread:
        """Tend while the server runs: jams every second, playlists left with the Backrooms every 20."""
        def run():
            for n in itertools.count():
                if stop.wait(1.0):
                    return
                try:
                    self.jams.tend()
                    if n % 20 == 0:
                        self.sharing.tend()
                except Exception:
                    logger.exception("social upkeep failed")
        return upkeep_thread("social", run)

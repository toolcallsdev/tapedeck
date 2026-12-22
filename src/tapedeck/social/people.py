"""Who is on this server, as other people see them."""
from .. import avatar
from ..privacy import Filter
from ..store import OWNER, Store
from .db import open_store


def person(account: str) -> dict:
    store = Store(account=account)
    username = store.login_for(account)
    return {"name": store.display_name() or username or account, "username": username,
            "avatar": avatar.url(account, store.avatar_version())}


def public_name(account: str) -> str | None:
    """The name this person chose to be shown, for people outside this server: never the one they sign in with."""
    return Store(account=account).display_name()


def hides(store: Store):
    """hides(store)(song): whether this person keeps the song from others, by their privacy rules."""
    return Filter("agent", store.rules()).hidden


def abroad(username: str) -> dict:
    """Someone who came through the Backrooms. Its photos are encrypted to its members, so there is none to show."""
    return {"name": username, "username": username, "avatar": None}


def others(account: str) -> list[str]:
    """The other accounts here that are turned on."""
    store = open_store(OWNER)
    return [a for a in [OWNER, *(row["name"] for row in store.accounts())] if a != account and not store.is_off(a)]


def directory(account: str) -> list[dict]:
    """Everyone else here, to share with or invite."""
    return [{"id": a, **person(a)} for a in others(account)]

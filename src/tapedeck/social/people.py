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


def check(account: str) -> None:
    """Refuse an account the owner keeps from jams and sharing. Everything in this package that acts for someone starts
    here, so no route has to know."""
    Store(account=account).check_may("social")


def takes_part(account: str) -> bool:
    """Still on this server, turned on, and allowed to use jams and sharing."""
    store = Store(account=account)
    return store._exists(store.db, account) and not store.is_off(account) and store.may(account)["social"]


def everyone() -> list[str]:
    return [OWNER, *(row["name"] for row in open_store(OWNER).accounts())]


def others(account: str) -> list[str]:
    """The other accounts here that are turned on and may use jams and sharing."""
    return [a for a in everyone() if a != account and takes_part(a)]


def directory(account: str) -> list[dict]:
    """Everyone else here, to share with or invite."""
    check(account)
    return [{"id": a, **person(a)} for a in others(account)]

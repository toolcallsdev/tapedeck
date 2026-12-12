"""Optional: ask Navidrome to rescan. Its file watcher normally picks new files up within ~5 s."""
import hashlib
import os
import re
import secrets

import requests

_SECRET_PARAM = re.compile(r"([?&](?:u|t|s))=[^&\s'\"<>]+")


def _scrub(text: str) -> str:
    return _SECRET_PARAM.sub(r"\1=REDACTED", text)


def configured() -> bool:
    return all(os.environ.get(k) for k in ("NAVIDROME_URL", "NAVIDROME_USER", "NAVIDROME_PASSWORD"))


def call(endpoint: str, **params) -> dict:
    salt = secrets.token_hex(6)
    token = hashlib.md5((os.environ["NAVIDROME_PASSWORD"] + salt).encode()).hexdigest()
    q = {"u": os.environ["NAVIDROME_USER"], "t": token, "s": salt, "v": "1.16.1", "c": "tapedeck", "f": "json", **params}
    url = f"{os.environ['NAVIDROME_URL'].rstrip('/')}/rest/{endpoint}"
    try:
        r = requests.get(url, params=q, timeout=(3, 10))
        r.raise_for_status()
    except requests.HTTPError as e:
        if e.response is not None and isinstance(getattr(e.response, "url", None), str):
            e.response.url = _scrub(e.response.url)
        if e.request is not None and isinstance(getattr(e.request, "url", None), str):
            e.request.url = _scrub(e.request.url)
        raise requests.HTTPError(_scrub(str(e)), response=e.response) from None
    except requests.RequestException as e:
        raise type(e)(_scrub(str(e))) from None
    body = r.json()["subsonic-response"]
    if body.get("status") != "ok":
        raise RuntimeError(body.get("error", {}).get("message", "Navidrome error"))
    return body


def scan() -> str:
    """startScan is admin-only in Navidrome; returns a short status line."""
    status = call("startScan").get("scanStatus", {})
    return f"scan started (songs: {status.get('count', '?')})"

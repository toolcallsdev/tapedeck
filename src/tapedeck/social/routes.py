"""HTTP for friends, shared playlists and jams (contract: docs/api.md, "Friends, shared playlists and jams").
Every route is for a signed-in person; agents get 403."""
import anyio
from starlette.routing import Route

from .. import server
from . import people


def _social(request):
    return request.app.state.social


async def _answer(request, fn, status: int = 200):
    """fn(social, account) on a worker thread, for a person."""
    account = server._owner_scope(request)
    return server.ok(await server._thread(lambda: fn(_social(request), account)), status)


async def _body(request) -> dict:
    server._owner_scope(request)  # refuse an agent before reading what it sent
    return await server.body(request)


async def friends(request):
    deck = server.deck(request)

    def answer(social, me):
        got = social.friends(me)
        marked = deck._catalog([f["track"] for f in got["friends"]])  # your own likes and downloads, never theirs
        return {**got, "friends": [{**f, "track": t} for f, t in zip(got["friends"], marked, strict=True)]}
    return await _answer(request, answer)


async def directory(request):
    return await _answer(request, lambda s, me: people.directory(me))


async def follow(request):
    data = await _body(request)
    return await _answer(request, lambda s, me: s.follow(me, data.get("id")))


async def settings(request):
    if request.method == "GET":
        return await _answer(request, lambda s, me: s.listening.settings(me))
    data = await _body(request)
    return await _answer(request, lambda s, me: s.listening.set_settings(me, data))


async def now(request):
    data = await _body(request)
    return await _answer(request, lambda s, me: s.listening.report(me, data.get("now"), server._player(request, data), data.get("book")))


# ---- shared playlists ------------------------------------------------------------------------
async def share(request):
    pid = request.path_params["pid"]
    if request.method == "GET":
        return await _answer(request, lambda s, me: s.sharing.state(me, pid))
    if request.method == "DELETE":
        return await _answer(request, lambda s, me: s.sharing.stop(me, pid))
    data = await _body(request)
    if data.get("to") == "backrooms":
        return await _answer(request, lambda s, me: s.sharing.send(me, pid, data.get("friends")))
    return await _answer(request, lambda s, me: s.sharing.make_link(me, pid, data.get("role")))


async def share_person(request):
    pid, other = request.path_params["pid"], request.path_params["person"]
    if request.method == "DELETE":
        return await _answer(request, lambda s, me: s.sharing.drop_person(me, pid, other))
    data = await _body(request)
    return await _answer(request, lambda s, me: s.sharing.set_person(me, pid, other, data.get("role")))


async def shared(request):
    deck, code = server.deck(request), request.path_params["code"]

    def answer(social, me):
        got = social.sharing.open(me, code)
        return {**got, "tracks": deck._catalog(got["tracks"])}
    return await _answer(request, answer)


async def shared_copy(request):
    return await _answer(request, lambda s, me: s.sharing.copy_code(me, request.path_params["code"]), 201)


async def shared_join(request):
    return await _answer(request, lambda s, me: s.sharing.join(me, request.path_params["code"]))


async def with_me(request):
    return await _answer(request, lambda s, me: s.sharing.with_me(me))


async def copy(request):
    return await _answer(request, lambda s, me: s.sharing.copy(me, request.path_params["pid"]), 201)


async def membership(request):
    return await _answer(request, lambda s, me: s.sharing.leave(me, request.path_params["pid"]))


# ---- jams ------------------------------------------------------------------------------------
WAIT_MAX = 25.0


def _jam_answer(request, state: dict) -> dict:
    """The queue with this person's own likes and downloads on it."""
    marked = server.deck(request)._catalog([q["track"] for q in state["queue"]])
    return {**state, "queue": [{**q, "track": t} for q, t in zip(state["queue"], marked, strict=True)]}


async def jams(request):
    if request.method == "GET":
        def answer(social, me):
            got = social.jams.mine(me)
            return {**got, "jam": got["jam"] and _jam_answer(request, got["jam"])}
        return await _answer(request, answer)
    data = await _body(request)
    return await _answer(request, lambda s, me: _jam_answer(request, s.jams.start(me, data)), 201)


async def jam_join(request):
    data = await _body(request)
    return await _answer(request, lambda s, me: _jam_answer(request, s.jams.join(me, data.get("code"))))


async def jam(request):
    """The state now, or with ?rev=&wait= as soon as it is no longer `rev`. Waiting holds no thread."""
    jam_id, q = request.path_params["id"], request.query_params
    account, jams_ = server._owner_scope(request), _social(request).jams
    until = anyio.current_time() + max(0.0, min(float(q.get("wait", 0)), WAIT_MAX))
    known = int(q.get("rev", -1))
    state = await server._thread(lambda: jams_.view(account, jam_id, request.state.key))
    while state["rev"] == known and state["state"] == "live" and anyio.current_time() < until:
        for _ in range(4):  # look for a change by someone else four times a second, and let the clock run once
            await anyio.sleep(0.25)
            if jams_.rev(jam_id) != known:
                break
        state = await server._thread(lambda: jams_.view(account, jam_id, request.state.key))
    return server.ok(await server._thread(lambda: _jam_answer(request, state)))


async def jam_act(request):
    data = await _body(request)
    return await _answer(request, lambda s, me: _jam_answer(request, s.jams.act(me, request.path_params["id"], data)))


async def jam_leave(request):
    return await _answer(request, lambda s, me: s.jams.leave(me, request.path_params["id"]))


async def jam_invite(request):
    data = await _body(request)
    if data.get("to") == "backrooms":
        return await _answer(request, lambda s, me: _jam_answer(request, s.jams.open_out(me, request.path_params["id"])))
    return await _answer(request, lambda s, me: _jam_answer(request, s.jams.invite(me, request.path_params["id"], data.get("people"))))


ROUTES = [
    Route("/api/social/friends", friends, methods=["GET"]),
    Route("/api/social/follow", follow, methods=["POST"]),
    Route("/api/social/people", directory, methods=["GET"]),
    Route("/api/social/settings", settings, methods=["GET", "PUT"]),
    Route("/api/social/now", now, methods=["POST"]),
    Route("/api/social/playlists", with_me, methods=["GET"]),
    Route("/api/social/playlists/{pid}/share", share, methods=["GET", "POST", "DELETE"]),
    Route("/api/social/playlists/{pid}/people/{person}", share_person, methods=["PUT", "DELETE"]),
    Route("/api/social/playlists/{pid}/copy", copy, methods=["POST"]),
    Route("/api/social/playlists/{pid}/membership", membership, methods=["DELETE"]),
    Route("/api/social/shared/{code}", shared, methods=["GET"]),
    Route("/api/social/shared/{code}/copy", shared_copy, methods=["POST"]),
    Route("/api/social/shared/{code}/join", shared_join, methods=["POST"]),
    Route("/api/jams", jams, methods=["GET", "POST"]),
    Route("/api/jams/join", jam_join, methods=["POST"]),
    Route("/api/jams/{id}", jam, methods=["GET"]),
    Route("/api/jams/{id}/act", jam_act, methods=["POST"]),
    Route("/api/jams/{id}/leave", jam_leave, methods=["POST"]),
    Route("/api/jams/{id}/invite", jam_invite, methods=["POST"]),
]

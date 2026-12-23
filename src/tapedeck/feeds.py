"""Genius feed cache, background spare queue, and debounced retuning.

Each `FeedCache` owns its own cached feeds, spare feeds, generation counters, locks,
and timers so isolated runtimes never share mutable globals. `feeds.py` never imports
`service.py`; callers pass a `make_deck(scope, account)` factory that carries the
originating `Runtime` into background build threads.
"""
from __future__ import annotations

import logging
import threading
import time
from collections.abc import Callable
from typing import Any

from .store import OWNER

logger = logging.getLogger("tapedeck")

FEED_TTL = 1800
SPARE_KEEPS = 12 * 3600  # how old a feed built ahead may be when somebody asks for a new one: they have not seen it
SPARE_DEPTH = 2  # two ready, so pulling twice in a row is instant too (owner pulls 2-3 times)
SPARE_QUIET = 20  # seconds without a new play or verdict before the feed built ahead is redone
FEED_REBUILD_AFTER = 3  # new listening events since the last build before Genius rebuilds itself


def _val(v):
    return v() if callable(v) else v


SUGGESTED = 3000  # songs remembered per listener with what suggested them: a few days of feeds and Autoplay


def impressions(base: dict) -> dict[str, float]:
    """Churn (YouTube 2016: "successive requests do not return identical lists"): songs the last feed showed near
    the front of a row count as an impression; older impressions fade by 0.7 per build. Played songs are
    banned from recommendations anyway, so what's left here is shown-but-not-played."""
    shown = {v: c * 0.7 for v, c in (base.get("shown") or {}).items() if c * 0.7 >= 0.2}
    for s in base.get("shelves") or []:
        for t in (s.get("items") or [])[:8]:
            v = t.get("video_id")
            if v and t.get("kind", "song") == "song":
                shown[v] = shown.get(v, 0.0) + 1.0
    return shown


def _unanswered(feed: dict) -> bool:
    """YouTube Music gave nothing for this feed: at most the listener's own history is in it."""
    return all(s.get("source") == "history" for s in feed["shelves"])


class FeedCache:
    """Owns cached feeds, prebuilt spares, refresh dedup, and quiet-period retune timers."""

    def __init__(
        self,
        *,
        ttl: float | Callable[[], float] = FEED_TTL,
        spare_depth: int | Callable[[], int] = SPARE_DEPTH,
        spare_quiet: float | Callable[[], float] = SPARE_QUIET,
        rebuild_after: int | Callable[[], int] = FEED_REBUILD_AFTER,
    ):
        self._ttl = ttl
        self._spare_depth = spare_depth
        self._spare_quiet = spare_quiet
        self._rebuild_after = rebuild_after

        self._feeds: dict[str, dict] = {}
        self._feed_locks: dict[str, threading.Lock] = {}
        self._feed_locks_guard = threading.Lock()
        self._refreshing: set[str] = set()
        self._refresh_lock = threading.Lock()
        self._spares: dict[str, list[dict]] = {}
        self._spare_locks: dict[str, threading.Lock] = {}
        self._spare_again: dict[str, tuple[bool, bool]] = {}
        self._spare_timers: dict[str, threading.Timer] = {}
        self._spare_gen: dict[str, int] = {}
        self._suggested: dict[str, dict[str, str]] = {}
        self._reset_epoch: int = 0
        self._spares_guard = threading.Condition()

    def get(self, key: str) -> dict | None:
        return self._feeds.get(key)

    def suggest(self, account: str, via: dict[str, str]) -> None:
        """What this listener is being shown, and which kinds of pick nominated each song. In memory only, newest last."""
        with self._spares_guard:
            seen = self._suggested.setdefault(account, {})
            for v, kinds in via.items():
                seen.pop(v, None)
                seen[v] = kinds
            for v in list(seen)[:max(0, len(seen) - SUGGESTED)]:
                del seen[v]

    def why(self, account: str, video_id: str, ends: bool) -> str | None:
        """What suggested this song to them; None when nothing did, so they found it themselves. `ends`: they finished or
        skipped it, and one suggestion is judged once, however often they play the song after that."""
        with self._spares_guard:
            seen = self._suggested.get(account, {})
            return seen.pop(video_id, None) if ends else seen.get(video_id)

    def feed_lock(self, key: str) -> threading.Lock:
        with self._feed_locks_guard:
            return self._feed_locks.setdefault(key, threading.Lock())

    def spare_lock(self, key: str) -> threading.Lock:
        with self._feed_locks_guard:
            return self._spare_locks.setdefault(key, threading.Lock())

    def _pop_spare(self, key: str) -> dict | None:
        """The next feed built ahead, taken off the queue. Call holding _spares_guard."""
        ready = self._spares.get(key)
        return ready.pop(0) if ready else None

    def forget(self, account: str) -> None:
        """Drop this account's built feeds (and the agent feed, for the owner) so the next one starts from scratch."""
        keys = ("owner", "agent", "owner:locked") if account == OWNER else (f"owner:{account}", f"owner:{account}:locked")
        with self._spares_guard:
            self._suggested.pop(account, None)
        to_cancel: list[threading.Timer] = []
        for cache_key in keys:
            with self._spares_guard:
                self._spare_gen[cache_key] = self._spare_gen.get(cache_key, 0) + 1
                self._spares.pop(cache_key, None)
                self._spare_again.pop(cache_key, None)
                old_timer = self._spare_timers.pop(cache_key, None)
                self._feeds.pop(cache_key, None)
            if old_timer is not None:
                to_cancel.append(old_timer)
        for timer in to_cancel:
            timer.cancel()

    def reset(self) -> None:
        """Cancel all timers, bump generation/epoch, and clear cached feeds and spares."""
        with self._spares_guard:
            self._reset_epoch += 1
            for k in set(self._feeds) | set(self._spares) | set(self._spare_timers) | set(self._spare_gen):
                self._spare_gen[k] = self._spare_gen.get(k, 0) + 1
            timers = list(self._spare_timers.values())
            self._spare_timers.clear()
            self._feeds.clear()
            self._suggested.clear()
            self._spares.clear()
            self._spare_again.clear()
            self._spares_guard.notify_all()
        for timer in timers:
            timer.cancel()

    def wait_for_builds(self, timeout: float = 5.0) -> bool:
        """Wait until no background spare build holds its lock. Returns True if all settled."""
        deadline = time.monotonic() + timeout
        while True:
            with self._feed_locks_guard:
                locks = list(self._spare_locks.values())
            if not any(lock.locked() for lock in locks):
                return True
            if time.monotonic() >= deadline:
                return False
            time.sleep(0.01)

    def start_spare(
        self,
        scope: str,
        account: str,
        key: str,
        *,
        make_deck: Callable[[str, str], Any],
        promote: bool = False,
        fresh: bool = False,
    ) -> None:
        """Build the next feed in the background, from the impressions of the one just served. One build at a
        time: asked again while one runs, it builds once more after (the running one used older listening)."""
        building = self.spare_lock(key)
        if not building.acquire(blocking=False):  # taken here, not in the thread, so two reads can't both start
            with self._spares_guard:
                p, f = self._spare_again.get(key, (False, False))
                self._spare_again[key] = (p or promote, f or fresh)
            return

        def release() -> None:
            building.release()
            with self._spares_guard:
                self._spares_guard.notify_all()  # a refresh waiting for this build stops waiting
                again = self._spare_again.pop(key, None)  # asked for after the builder's last look (or it failed)
            if again is not None:
                self.start_spare(scope, account, key, make_deck=make_deck, promote=again[0], fresh=again[1])

        def run() -> None:
            d = None
            try:
                d = make_deck(scope, account)
                d.background = True
                self.build_spare(d, key, promote, fresh)
            except Exception:
                logger.exception("building the next Genius feed failed")
            finally:
                if d is not None:
                    d.close()
                release()

        try:
            threading.Thread(target=run, name="tapedeck-feed-spare", daemon=True).start()
        except RuntimeError:  # can't start a thread: never leave the lock held, or every refresh would hang
            logger.exception("could not start building the next Genius feed")
            building.release()
            with self._spares_guard:
                self._spare_again.pop(key, None)
                self._spares_guard.notify_all()

    def _fire_spare_timer(
        self,
        scope: str,
        account: str,
        cache_key: str,
        epoch: int,
        gen: int,
        promote: bool,
        fresh: bool,
        make_deck: Callable[[str, str], Any],
    ) -> None:
        with self._spares_guard:
            if self._spare_timers.get(cache_key) is threading.current_thread():
                self._spare_timers.pop(cache_key, None)
            if self._reset_epoch != epoch or self._spare_gen.get(cache_key, 0) != gen:
                return
        self.start_spare(scope, account, cache_key, make_deck=make_deck, promote=promote, fresh=fresh)

    def get_feed(
        self,
        deck,
        *,
        refresh: bool = False,
        wait: bool = False,
        make_deck: Callable[[str, str], Any],
    ) -> dict:
        ttl = _val(self._ttl)
        sig = deck._sig()
        base = self._feeds.get(deck.key)
        must = not base or base.get("sig") != sig
        expired = bool(base) and (time.time() - base["generated"] > ttl or (deck.scope == "owner" and _unanswered(base)))
        cleared = False
        if refresh or must or (expired and wait):
            with self.feed_lock(deck.key):  # only builders wait here; readers of a cached feed never do
                base = self._feeds.get(deck.key)
                if deck.background and base is None:
                    return {}  # the feed this was to renew was dropped since (forget): nobody is waiting for a new one
                must = not base or base.get("sig") != sig
                expired = bool(base) and time.time() - base["generated"] > ttl
                if refresh or must or expired:
                    with self._spares_guard:
                        epoch = self._reset_epoch
                        gen = self._spare_gen.get(deck.key, 0)
                    shown = impressions(base) if base and not must else {}
                    spare = self.take_spare(deck, sig, refresh) if (refresh or expired) and not must else None
                    new = spare or deck._build(shown)
                    if base and not must and len(new["shelves"]) < len(base["shelves"]) // 2:
                        # YouTube Music failing mid-build (rate limit, outage) yields a near-empty feed: keep the
                        # good one and try again in 5 minutes instead of caching the thin one for 30.
                        logger.warning("Genius rebuild came back thin (%d shelves vs %d); keeping the old feed",
                                       len(new["shelves"]), len(base["shelves"]))
                        base["generated"] = time.time() - ttl + 300
                        return deck._serve(base)
                    in_full = base is None and new.get("partial") and deck.scope == "owner"
                    base = new
                    base["sig"] = sig  # a rule added anywhere (CLI too) invalidates the agent feed
                    if not spare:  # a spare keeps the count it was built from
                        base["events"] = deck._tuning_count()
                    old = bool(spare) and time.time() - spare["generated"] > ttl
                    if spare:
                        base["generated"] = time.time()  # new to them from now on
                    base["shown"] = shown
                    with self._spares_guard:
                        cleared = self._reset_epoch != epoch or self._spare_gen.get(deck.key, 0) != gen
                        if not cleared:
                            self._feeds[deck.key] = base
                    if not cleared:
                        if deck.scope == "owner":
                            deck._prefetch_feed(base["shelves"])
                        if in_full:  # the first feed was served short of time: swap the full one in when it is built
                            self.start_spare(deck.scope, deck.account, deck.key, make_deck=make_deck, promote=True, fresh=True)
                        elif refresh or spare:
                            self.start_spare(deck.scope, deck.account, deck.key, make_deck=make_deck, fresh=old or not spare)
                expired = False
        if expired:
            start_refresh = False
            with self._refresh_lock:
                if deck.key not in self._refreshing and not self.feed_lock(deck.key).locked():
                    self._refreshing.add(deck.key)
                    start_refresh = True
            if start_refresh:
                scope, account, cache_key = deck.scope, deck.account, deck.key

                def rebuild():
                    d = None
                    try:
                        d = make_deck(scope, account)
                        d.background = True
                        if scope == "owner":  # without the feed lock: a refresh right after opening doesn't wait
                            self._renew(d, cache_key)
                        else:
                            d.feed(_wait=True)
                    except Exception:
                        logger.exception("background Genius rebuild failed")
                    finally:
                        if d is not None:
                            d.close()
                        with self._refresh_lock:
                            self._refreshing.discard(cache_key)

                try:
                    threading.Thread(target=rebuild, name="tapedeck-feed-refresh", daemon=True).start()
                except RuntimeError:
                    with self._refresh_lock:
                        self._refreshing.discard(cache_key)
                    logger.exception("could not start background Genius rebuild")
        elif deck.scope == "owner" and not refresh and not cleared:
            self.keep_spare_ready(deck, make_deck=make_deck)
        return deck._serve(base)

    def take_spare(self, deck, sig: str, refresh: bool = False) -> dict | None:
        """The feed built ahead, if it still fits: same privacy rules, under the TTL, and not from before a history
        clear. A refresh takes an older one too: it is new to them, and it is here now. Songs disliked or skipped
        since it was built are taken out of it, so a verdict shows on this refresh without a wait. Waits only when
        none is ready and one is being built right now."""
        ttl = SPARE_KEEPS if refresh else _val(self._ttl)
        building = self.spare_lock(deck.key)
        with self._spares_guard:
            gen = self._spare_gen.get(deck.key, 0)

            def fits(spare: dict) -> bool:
                return (spare.get("sig") == sig and time.time() - spare["generated"] <= ttl
                        and spare.get("gen") == gen)  # not built from listening history that was cleared since

            def pop() -> dict | None:
                while (spare := self._pop_spare(deck.key)) and not fits(spare):
                    pass
                return spare

            spare = pop()
            # Part built already: waiting for it beats a build from scratch. Woken when it lands, not when the
            # builder's queue of rebuilds is done; the timeout re-checks so a missed wake-up can't hang a refresh.
            while spare is None and building.locked():
                self._spares_guard.wait(1)
                gen = self._spare_gen.get(deck.key, 0)
                spare = pop()
        if not spare:
            return None
        gone = deck.store.disliked() | deck.store.recent_skips()
        for s in spare["shelves"]:
            s["items"] = [t for t in s.get("items") or [] if t.get("video_id") not in gone]
        spare["shelves"] = [s for s in spare["shelves"] if s["items"]]
        return spare

    def keep_spare_ready(self, deck, *, make_deck: Callable[[str, str], Any]) -> None:
        """On an ordinary read: top up what is built ahead, or redo it if it will expire soon."""
        if deck.key not in self._feeds:
            return
        ttl = _val(self._ttl)
        depth = _val(self._spare_depth)
        with self._spares_guard:
            ready = list(self._spares.get(deck.key) or [])
        if self.spare_lock(deck.key).locked():
            return
        if ready and time.time() - ready[0]["generated"] > ttl - 300:
            self.start_spare(deck.scope, deck.account, deck.key, make_deck=make_deck, fresh=True)
        elif len(ready) < depth:
            self.start_spare(deck.scope, deck.account, deck.key, make_deck=make_deck)

    def schedule_retune(self, deck, *, make_deck: Callable[[str, str], Any]) -> None:
        """After new listening: once Genius would retune (FEED_REBUILD_AFTER new plays or verdicts), redo the feed
        built ahead after SPARE_QUIET seconds without another one, so a burst of skips costs one build."""
        base = self._feeds.get(deck.key)
        if not base:
            return
        rebuild_after = _val(self._rebuild_after)
        quiet = _val(self._spare_quiet)
        with self._spares_guard:
            ready = list(self._spares.get(deck.key) or [])
            epoch = self._reset_epoch
            gen = self._spare_gen.get(deck.key, 0)
        count = deck._tuning_count()
        promote = count - base.get("events", 0) >= rebuild_after  # the next open shows it re-ranked too
        # The one built ahead may be newer than the one on screen: it is only reason to wait when neither is behind.
        if ready and not promote and count - ready[0].get("events", 0) < rebuild_after:
            return
        timer = threading.Timer(
            quiet,
            self._fire_spare_timer,
            args=(deck.scope, deck.account, deck.key, epoch, gen, promote, True, make_deck),
        )
        timer.daemon = True
        with self._spares_guard:
            if self._reset_epoch != epoch or self._spare_gen.get(deck.key, 0) != gen or deck.key not in self._feeds:
                return
            old = self._spare_timers.pop(deck.key, None)
            self._spare_timers[deck.key] = timer
        if old:
            old.cancel()
        try:
            timer.start()
        except RuntimeError:
            with self._spares_guard:
                if self._spare_timers.get(deck.key) is timer:
                    self._spare_timers.pop(deck.key, None)
            logger.exception("could not start feed retune timer")

    def build_spare(self, deck, key: str, promote: bool = False, fresh: bool = False) -> None:
        """Runs holding spare_lock(key). With `fresh`, replace what is built ahead (from older listening), and
        with `promote` first build a new current feed too; then top up to SPARE_DEPTH. Each result is swapped in
        only when done, so whatever is ready stays usable the whole time."""
        depth = _val(self._spare_depth)
        while True:
            ok = self._build_ahead(deck, key, promote, fresh)
            while ok:
                with self._spares_guard:
                    if len(self._spares.get(key) or []) >= depth:
                        break
                ok = self._build_ahead(deck, key, False, False)
            with self._spares_guard:
                if key not in self._spare_again:
                    return
                promote, fresh = self._spare_again.pop(key)

    def _promote(self, deck, key: str, base: dict, current: dict, epoch: int) -> None:
        """Swap a newly built feed in for `base` right away, unless history was cleared or rules changed meanwhile. The
        feed lock is never waited for: a refresh holding it may be waiting for this build, and gets the feed then."""
        def still_fits() -> bool:
            return (self._feeds.get(key) is base and base.get("sig") == current["sig"] and self._reset_epoch == epoch
                    and self._spare_gen.get(key, 0) == current["gen"])

        lock = self.feed_lock(key)
        if not lock.acquire(blocking=False):
            with self._spares_guard:
                if still_fits():
                    self._spares[key] = [current]
                    self._spares_guard.notify_all()
            return
        try:
            with self._spares_guard:
                swapped = still_fits()
                if swapped:
                    self._feeds[key] = current
            if swapped and deck.scope == "owner":
                deck._prefetch_feed(current["shelves"])
        finally:
            lock.release()

    def _renew(self, deck, key: str) -> dict | None:
        """Build a new current feed and swap it in. None when there is none to renew or YouTube Music failed mid-build:
        what is there stays, and is tried again in 5 minutes."""
        base = self._feeds.get(key)
        if not base:
            return None
        events, sig, shown = deck._tuning_count(), deck._sig(), impressions(base)
        with self._spares_guard:
            epoch, gen = self._reset_epoch, self._spare_gen.get(key, 0)
        current = deck._build(shown)
        if len(current["shelves"]) < len(base["shelves"]) // 2:
            base["generated"] = max(base["generated"], time.time() - _val(self._ttl) + 300)
            return None
        current.update(sig=sig, events=events, gen=gen, shown=shown)
        self._promote(deck, key, base, current, epoch)
        return current

    def _build_ahead(self, deck, key: str, promote: bool, fresh: bool) -> bool:
        base = self._feeds.get(key)
        if not base:
            return False
        depth = _val(self._spare_depth)
        events, sig = deck._tuning_count(), deck._sig()
        with self._spares_guard:
            epoch = self._reset_epoch
            gen = self._spare_gen.get(key, 0)
        current = self._renew(deck, key) if promote else None
        if promote and current is None:
            return False
        with self._spares_guard:
            ready = list(self._spares.get(key) or [])
        after = current or (ready[-1] if ready and not fresh else base)  # what this one is shown after
        shown = impressions(after)
        spare = deck._build(shown)
        if _unanswered(spare) or len(spare["shelves"]) < len(base["shelves"]) // 2:
            return False  # YouTube Music failed mid-build; the next refresh builds on the spot instead
        spare.update(sig=sig, events=events, gen=gen, shown=shown)
        now = self._feeds.get(key)
        with self._spares_guard:
            cleared = self._reset_epoch != epoch or self._spare_gen.get(key, 0) != gen
        if now is None or now.get("sig") != sig or cleared:
            return False  # history cleared or rules changed while building: built from the old state
        with self._spares_guard:
            if self._reset_epoch != epoch or self._spare_gen.get(key, 0) != gen:
                return False
            self._spares[key] = [spare] if fresh else [*(self._spares.get(key) or []), spare][-depth:]
            self._spares_guard.notify_all()
        return True

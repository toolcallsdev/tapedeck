# tapedeck HTTP API (v0.2)

Base URL: `http://<your-server>:4540` (the default port; change it with `tapedeck serve --port` or `TAPEDECK_PORT`). Plain JSON over HTTP; no HTTP/2, websockets or WebP anywhere, so an iOS 13 client works too.

## Auth and scope
- **Sign in with a username and password** (like Sonarr/Radarr): `POST /api/login {username, password}` → `{token, account, username}`. The token is this device's session; send it like any other token. `POST /api/logout` ends it. 401 = wrong pair, 403 = right, but an admin turned the account off, 429 = 8 wrong tries from one address in 10 minutes. Set logins on the server: `tapedeck account add NAME` (asks for a password), `tapedeck account password NAME [--username U]` (NAME is their username, or the account's permanent name, and can be `owner`; a new password signs that account's devices out). `whoami` also returns `username` and `history_encrypted`.
- **Pair a phone with a QR code** (no password typed on the phone):
  - `POST /api/pair` (signed in; agent tokens get 403) → `{code, expires_in, expires_at}`. `code` is 12 characters from `ABCDEFGHJKLMNPQRSTUVWXYZ23456789`; it works once and expires after `expires_in` seconds (300). The server keeps only its SHA-256, and one waiting code per account: a new code, a new password or removing the account voids the old one. Show it as `XXXX-XXXX-XXXX` and as a QR code holding `tapedeck://pair-login?server=<URL-encoded server address>&code=<code>`. The link never holds a token or a password.
  - `POST /api/pair/claim {code}` (no token) → `{token, account, username}`, exactly like `/api/login`: a new session for the account that made the code, with the rights a password sign-in gives. Dashes, spaces and lowercase in `code` are ignored. 400 = no code, 401 = wrong, used or expired code (all three look the same), 429 = 8 wrong tries from one address in 10 minutes (shared with wrong passwords). `username` is null when the account has no username and password (an owner signed in with the env token).
- Every `/api/*` route except `/api/health`, `/api/login` and `/api/pair/claim` needs a token: `Authorization: Bearer <token>`. Media players that can't set headers (AVPlayer URLs, `<audio>`, `<img>`) use `?t=<token>` instead.
- **Owner token** (`TAPEDECK_OWNER_TOKEN`): sees everything. Use it in your own client apps and the web UI.
- **Agent token** (`TAPEDECK_AGENT_TOKEN`): the agent view.
  - Anything private is left out of personal lists (library, feed, likes, taste, jobs). There are no file paths and no history.
  - Privacy rules and events return 403.
  - A song an agent asked for itself is never hidden from it in the library and the jobs, because that would reveal a rule. What you play and like still is.
  - Agents always get proxied audio, never the owned file.
  - Everything else agents may do (library, feed, likes, downloads, activity, undo) follows the owner's permissions at `/api/permissions`. With `library` or `likes` off, no song is marked `owned` or `liked` for them either.
- **Person tokens** (`tapedeck account add NAME`, printed once; only a hash is stored): owner scope, but their own account. Each person has their own listening events, history, likes, taste and Genius feed. The downloaded library is shared, except songs the owner (or an agent for them) downloaded and hides: others get those only when they asked for the same song. A person sees and undoes only the download jobs they started. Privacy rules and agent permissions belong to the `owner` account (agents only ever see it), so they are 403 for anyone else. `agent` and `owner` are reserved names. `tapedeck account list|remove NAME`; a removed person's token gets 401 at once.
- The owner token is the `owner` account; agents always see the `owner` account, filtered.
- The env tokens live in `~/.config/tapedeck/env` on the server. Print one with `tapedeck token --show owner|agent`.
- `/mcp` is MCP Streamable HTTP for agents. It always runs in agent scope. How to connect one: [the README](../README.md#connect-an-ai-agent-mcp).

Errors are `{"error": "..."}` with:
- 400: bad input, or a JSON body over 4 MB (64 KB on the routes that need no token, 200 MB on `/api/my/import`);
- 401: no or wrong token;
- 403: owner-only, or something the owner doesn't let you do (the sentence says whom to ask);
- 404: not found;
- 409: undo of a job that is still running, a username that is taken, a setting that is fixed where the server is started, or something that would lose an encrypted history;
- 413, 415: a picture that is too large, or in another format;
- 502: YouTube or Spotify upstream, including "YouTube refused the audio".

## Admin
`/api/admin/*` is for the owner and the people the owner makes admins; a person or an agent token gets 403. You can act only on accounts below your own rank (`owner` > `admin` > `person`), give only a role below your own, and never disable, delete, re-role or password-reset yourself. Answers carry `Cache-Control: no-store`. Times are Unix seconds, sizes are bytes, `null` means not known.

| Method | Path | Returns |
|---|---|---|
| GET | `/api/admin/users` | `{users:[user]}`: `account` (permanent id), `username`, `display_name`, `avatar`, `role`, `disabled`, `you`, `created`, `last_seen`, `sessions`, `plays`, `minutes`, `plays_week`, `minutes_week` (all four `null` when `history_encrypted`), `downloads`, `playlists`, `history_encrypted`, `may` and `may_set` (below), and `can: {edit, password, role, disable, delete, sessions}`, what you may do to them. You yourself also have `password_command`: what to run in a terminal on the server to set your own password |
| POST | `/api/admin/users` | body `{username, password, display_name?, role?}` → 201 user; 409 when the username is taken |
| GET, PATCH | `/api/admin/users/{account}` | one user. PATCH takes any of `{username, display_name, role, disabled, may}`, all or nothing. Disabling signs them out everywhere, stops their downloads at the next song and keeps their data |
| DELETE | `/api/admin/users/{account}` | removes the login, history, likes, playlists and picture for good. Music they downloaded stays; downloads still running or in line stop at the next song |
| POST | `/api/admin/users/{account}/password` | body `{password, forget_history?}` → `{ok, signed_out}`; ends every session, pairing code and old account token. For someone with an encrypted history: 409 `{error, needs: "forget_history"}` until the body has `forget_history: true`, which erases that history, their likes and dislikes, and starts a new one, still encrypted |
| GET, DELETE | `/api/admin/users/{account}/sessions[/{id}]` | the devices signed in, `{id, device, created, last_seen, current}`; DELETE signs out one or all (on yourself: all but this one) |
| DELETE | `/api/admin/users/{account}/avatar` | removes their picture |
| GET | `/api/admin/overview` | `{server, storage, counts, navidrome, youtube, jobs, now_playing, activity}` for a dashboard; answers in about 2 s even when Navidrome or the music drive doesn't |
| GET | `/api/admin/now-playing` | `{now_playing:[{user, device, started, private, track}]}`, one per device. `user.history_encrypted` tells why a song is private: true when it is their own encryption, not a song the owner hides |
| GET | `/api/admin/activity?kind=all\|plays\|downloads\|people&limit=&before=` | `{activity:[{at, kind, what, text, user, private, track}], next}`; pass `next` back as `before` for older entries |
| GET | `/api/admin/jobs?limit=` | `{jobs}`: everyone's downloads and library imports, unfinished first |
| POST | `/api/admin/library/scan` | asks Navidrome to rescan and measures the music folder again → 202 `{navidrome, measuring}`. Deletes nothing |

A song the owner marked private reads `private: true, track: null` for every other admin. So does every song of someone with an encrypted history, for everyone; their plays are missing from the activity list and the counts.

## Encrypted listening history
Off by default, for each person apart. While it is on, only that person's password opens what they listened to: not the server's owner, not an agent, not someone with a copy of the server's files.

| Method | Path | Returns |
|---|---|---|
| PUT | `/api/privacy/encryption` | body `{on, password}` → `{history_encrypted, signed_out}`. Turning it on encrypts what is there and signs out their other devices (`signed_out` of them); turning it off opens everything again and signs out nobody. 403 `That password isn't right` (counts for the sign-in limit, then 429). 409 for a fixed token (owner, agent or old account token), while an import is running, or when part of the history is damaged |
| POST | `/api/profile/password` | body `{current, password}` → `{ok, signed_out}`: your own new password. This device stays signed in, the others don't, and an encrypted history stays readable. 403, 409 and 429 as above |

- **What it protects:** the files, their copies and backups made later, and everything the server answers. Whoever runs the server could still change its program to catch the password at sign-in.
- **A forgotten password is a lost history.** Nobody can reset it. An admin can only give a new password together with an empty history (`forget_history`).
- The key is random. It is stored only wrapped: by the password (scrypt), by each signed-in device's token and by a waiting pairing code (HKDF-SHA256). The server keeps only hashes of tokens and codes. Rows are AES-256-GCM.
- In memory, a key lives as long as the request that brought it or the work it started (building a feed, an import). The opened history is dropped 10 minutes after its last use, and at once when the last device signs out.
- Encrypted: plays, skips, finishes, likes, dislikes, and plays and likes brought over from another service. Kept in memory only for that person: the feed, lookups at other services, pictures, and a jam they are in (a restart ends it). While anyone on the server has it on, the log names no song.
- Not encrypted: playlists, downloads, followed artists, onboarding picks, privacy rules, the Audiobookshelf sign-in (whoever has it can read there which books someone is in and where), how many events there are and in which order they came, and when each device was last seen. Backups made earlier are not changed.
- A session token opens the history too, and `?t=<token>` puts it in an address: a proxy in front of the server must not log addresses.
- With the fixed owner token, or as an agent, an encrypted owner's history, recap, likes, taste, profile, export and `POST /api/events` answer 403. The feed and Autoplay answer as for a new account. `whoami` has `history_locked: true` for such a token.
- `tapedeck account password NAME` asks for the password so far as well (with `--password-stdin`: the second line) and keeps the history; `--forget-history` does without it and erases the history. `tapedeck account add NAME --encrypt-history` starts out encrypted.
- Sharing what you play with people here still works, live: they see what plays now and never what played last. Plays of an encrypted owner no longer tune the anonymous YouTube visitor.

### What people may do
`may: {download, import, social}` says what someone may do right now: download music, import playlists, use jams and sharing. `may_set` has the same three, each `true`, `false`, or `null` when they follow the server's own rule (`people` in the settings below; everything is allowed until someone changes it). Change it with PATCH `{"may": {"download": false}}`; `null` makes them follow the server again. You can set it for people below your own rank.
- The owner and admins always may. Agents follow `/api/permissions` instead.
- What someone may not do answers 403 with a sentence, such as "Ask the owner of this server to let you download music". That covers `/api/downloads` (songs still waiting in line too), `/api/my/playlists/import`, `/api/my/import`, and every `/api/social/*` and `/api/jams*` route.
- `/api/social/now` and `/api/backrooms/now` answer `{"shared": false}` instead, because players report every song.
- While someone may not use jams and sharing, others don't see them, and the playlists they shared are closed. Both come back when they may again.

### Server settings
| Method | Path | Returns |
|---|---|---|
| GET | `/api/admin/settings` | `{name, library, library_ok, library_locked, sleep: "3-8", sleep_locked, navidrome: {url, user, has_password, locked}, people: {download, import, social}}` |
| PATCH | `/api/admin/settings` | any of `{name, library, sleep, navidrome: {url?, user?, password?}, people: {…}}`, all or nothing → the whole object. It works at once and stays after a restart |
| POST | `/api/admin/settings/navidrome/test` | body like `navidrome`; what is missing is taken from the saved sign-in → `{ok, detail}`. Saves nothing |

- `name`: what the server is called, 40 characters at most. An empty name makes it "Tapedeck" again. Everyone reads it as `server_name` in `whoami`.
- `library`: the music folder. Only the owner can change it. It must be a full path to a folder that exists on the server and that Tapedeck can write to. System folders, hidden folders and Tapedeck's own data folder are refused. Files are never moved: songs in the old folder stay there and keep playing. `library_ok` is false when the folder is gone or can't be written to; `library` is `null` when none is set.
- `sleep`: seconds to wait between downloads, "least-most", up to 600.
- `navidrome`: `password` is never returned. A new address needs the password again (400), because the saved one is sent to the saved address only. An empty `url` turns Navidrome off.
- `*_locked: true`: the value was set in the environment where the server is started (Docker's `-e`, a service file). That wins, so changing it here answers 409. Values in the settings file `~/.config/tapedeck/env` are not locked: that file is where these routes save the folder, the pause and the Navidrome sign-in.
- The port, the tokens, the data folder and `TAPEDECK_ON_STREAM_BLOCKED` can't be changed over HTTP.

## Profile pictures
| Method | Path | Returns |
|---|---|---|
| PUT | `/api/profile/avatar` | the raw bytes of a JPEG, PNG or WebP (10 MB at most) → `{avatar}`. The server crops the middle square and draws it again as a 512 px JPEG, so no EXIF or location is kept. 413 too large, 415 another format, 400 unreadable |
| DELETE | `/api/profile/avatar` | `{avatar: null}` |
| GET | `/api/avatars/{account}?v=…` | the JPEG, for any signed-in person. Use the `avatar` address as given; it changes with the picture, so it can be cached for good |

## Track object
Search results, feed items and album tracks all have this shape:
```json
{"title": "Loser", "artists": ["Tame Impala"], "duration": 224, "album": "Deadbeat",
 "video_id": "MX7FSAnRPug", "album_id": "MPREb_…", "artist_id": "UC…", "playlist_id": null,
 "spotify_id": null, "kind": "song", "cover": "https://lh3.googleusercontent.com/…=w544-h544-l90-rj",
 "owned": false, "liked": false}
```
- `kind` is one of `song | album | artist | playlist`.
- Songs have a `video_id`. Albums have an `album_id`, artists an `artist_id`, playlists a `playlist_id`.
- `owned` and `liked` appear only on songs.
- Never load `cover` directly from the phone. Load it as `/api/cover?u=<urlencoded cover>&s=<px>&t=<token>`. That returns JPEG or PNG, and Google never sees the phone.

## Routes
| Method | Path | Returns |
|---|---|---|
| GET | `/api/health` | `{ok, name:"tapedeck", version, pieces}`. No token needed; use it to detect the server. |
| GET | `/api/whoami` | `{scope, account, username, permissions, may, server_name, role, display_name, avatar, history_encrypted, history_locked}`; `may` is [what you may do](#what-people-may-do), to hide the rest; `role` is `owner`, `admin`, `person` or (agent token) `agent` |
| GET | `/api/lyrics/{video_id}` | `{source, synced, lines: [{t, text}]}`; `t` is seconds, or null when not synced. Timed lyrics win (YouTube Music, then LRCLIB), then plain. 404 when none. Only title and artist go to LRCLIB. |
| GET, PUT | `/api/permissions` | agent permissions `{library, feed, likes, download, jobs: bool, undo: "off"\|"own"\|"all"}`; PUT (owner only) changes any subset |
| POST | `/api/check-stream` | owner: test that YouTube audio is reachable from the server's network now → `{youtube, detail}` |
| GET | `/api/update` | owner only. `{version}`: the released version when it is newer than this server and the server was set up by `chromebook.sh`, else `null` |
| GET | `/api/status` | version, yt_dlp, downloads, queue, navidrome, feed_age, permissions, `youtube: {youtube, at, detail}` (owner also gets private_rules, events, library, vpn_switch_requested, and `sources`, see [Feed sources](#feed-sources)) |
| GET | `/api/feed[?refresh=1][&tz=]` | `{generated, cold_start, shelves:[{id, title, subtitle?, source, items:[Track]}]}`. `tz` is minutes behind UTC (JavaScript's `getTimezoneOffset()`), as for the recap; the last one sent is kept per account and names the time-of-day row. `source`: `genius` (ranked from your plays), `history` (your own plays), `youtube-visitor` (your anonymous YouTube Music visitor), `youtube` (the same for everyone) |
| GET | `/api/search?q=&kind=songs\|albums\|artists&limit=` | `[Track]` |
| GET | `/api/search?q=&kind=all&limit=` | `{songs:[Track], albums:[Track], artists:[Track]}` from one upstream search (~0.5 s vs ~1.3 s for three). Use this for a merged results list. |
| GET | `/api/album/{album_id}` | `{album_id, title, year, artists, cover, tracks:[Track]}` |
| GET | `/api/artist/{artist_id}` | `{artist_id, name, cover, songs, albums, singles, related}` |
| GET | `/api/playlist/{playlist_id}` | `{playlist_id, title, cover, tracks}`; a Spotify playlist also has `truncated`: Spotify shows only the first 100 songs, so there may be more |
| GET | `/api/radio/{video_id}` | `[Track]`, up to 50 similar songs |
| GET | `/api/track/{video_id}` | Track |
| GET | `/api/spotify?link=` | `{name, truncated, tracks}` (Spotify's own data, not matched yet) |
| GET | `/api/stream/{video_id}` | `audio/mp4` (AAC). Supports `Range` (206). Owned songs are served from disk (from YouTube while the drive with them gives no answer), but a player (its token) that got a part of the song from YouTube in the last 6 hours keeps getting it from there: the two files differ, so parts of them can't be mixed (a request from the start gets the file when YouTube gives no answer within seconds). |
| GET | `/api/hls/{video_id}/index.m3u8` | The same song, not encoded again, as an HLS playlist with pieces of about 2 s (`…/y/init.mp4`, `…/y/0.m4s`, …). Apple's players start much sooner with it on a slow network, because they read all of a YouTube file's headers before they play it. The addresses in it carry the query of the request, so pass the token as `?t=`. A file that can't be cut up is redirected (307) to `/api/stream`. A server has this route when `/api/health` says `pieces: true`. |
| GET | `/api/cover?u=&s=` | JPEG or PNG, Google image hosts only |
| GET | `/api/library?limit=200` | tapedeck's downloads, newest first, 5000 at most (owner also gets `path`). `job` is the download that added the song, to undo it: the owner gets it on every song (`null` for one an earlier Tapedeck saved, found again in the music folder), a person only on what they downloaded (else `null`), an agent never |
| GET | `/api/likes` | `[Track]` |
| GET | `/api/dislikes?limit=200` | the songs you don't want recommended, the last one first: `[{at, track}]` (`at` in seconds, 1000 at most). Your own account only; the agent token gets 403 |
| DELETE | `/api/dislikes/{video_id}` | take it back: the song may be recommended again, and it does not become liked → `{removed: 1}`, or 404 when it isn't on the list |
| GET | `/api/taste` | top artists `[{name, artist_id, score?}]` |
| GET | `/api/history?limit=` | your own events, newest first: `[{id, ts, video_id, title, artist, artists: [name], album, album_id, artist_id, cover, event}]` (`artist` is the names in one text; to play or like the song again send `artists`; person tokens only) |
| DELETE | `/api/history` | clear your listening history (plays, finishes, skips). Likes and dislikes stay. Genius rebuilds from what's left. → `{removed}` |
| DELETE | `/api/history/{id}` | remove one history entry → `{removed: 1}` or 404 |
| GET | `/api/recap?period=2026-12&tz=` | your week (`week`: the last 7 days), month (`YYYY-MM`) or year (`YYYY`): `{label, plays, songs, artists, minutes, untimed, top_songs: [{video_id, title, artist, cover, plays}], top_artists: [{name, plays, artist_id, cover}], busiest_day, years}`. `tz` is JavaScript's `getTimezoneOffset()`. Minutes add the time each play ran (the whole length of a song with a `finish`, a skipped one until the skip), plus the time each imported Spotify play ran; `untimed` counts plays whose length isn't known. Imported Spotify listening history counts with Tapedeck's own plays; a song is one song across both when its title and lead artist match (a song only Spotify knows has no `video_id` or `cover`). `years`: every year from the first play to this one, newest first. Owner scope only (agents get 403). |
| GET | `/api/my/outside` | `{spotify: {plays, first, last}}`: how many plays an imported Spotify history holds and the times (seconds, UTC) of the first and last; `plays` is 0 and the times `null` when there is none. Owner scope only. |
| GET | `/api/autoplay/{video_id}?exclude=id,id&limit=10` | what to play after this song when the queue ends: YouTube Music's Up Next re-ranked by your taste, with recent plays, skips, dislikes and `exclude` (your queue) removed, max 2 per artist, about 1 in 4 from a favourite's radio. Top 2 are prefetched. |
| POST | `/api/events` | owner only. Body `{"track": Track, "event": "play\|finish\|skip\|like\|unlike\|dislike", "at"?}`. `at` (Unix seconds) is for an event that waited in the app for a connection: when it happened. Without it, and when it is in the future or more than 90 days ago, the event counts as now. A play, finish or skip from before the account last cleared its history or reset its taste is answered but not kept. |
| POST | `/api/downloads` | Body `{"items":[{"video_id"}\|{"album_id"}\|{"playlist_id"}\|{"spotify": link}], "label"?}`. Returns 202 with the job. Without a `label` the job is named after what is found for the first item; until then its label has the id. |
| GET | `/api/jobs?limit=` | `[{id, status: queued\|running\|done\|failed\|undone, label, actor, total, done, failed, added, created, finished}]`. Each item is looked up when the songs before it are saved; until then it counts as one song in `total`. `done` counts songs that were in the library already too; `added` is the files this job made, which undo deletes (not sent to agents) |
| POST | `/api/jobs/{id}/undo` | owner only. Deletes exactly the files that job wrote; 404 when it wrote none. Files in a folder that is missing or empty (its drive is not connected) can be undone later: 400, and nothing changes, when that is all of them. |
| GET, POST | `/api/private` | owner only. Lists rules, or adds one with body `{kind: song\|artist\|album, key, ref?, label?}`. For an album the server also looks up its songs, because one saved from Search doesn't name its album; when YouTube Music doesn't answer it asks again later. |
| GET | `/api/private/check?video_id=…` | Owner scope only. Returns `{"private":true}` for hidden songs, artists or albums, uncertain catalog results, and any song while the account's Backrooms link is paused. Publish only on an explicit `false` from a successful response. |
| DELETE | `/api/private/{id}` | owner only |
| PATCH | `/api/backrooms` | the owner account only. `{"paused": bool}` pauses or resumes sharing without the link's token → the same answer as GET. A pause made here holds: a PUT of the same link with `"paused": false`, which the Mac app sends at every start, does not end it. PATCH `false` does, and so does Pause and then Resume in the Mac app. That app adds `?linked=<SHA-256 of its link's token, in hex>` to its own PATCH. When that is the link the server holds, the pause ends with its PUT too; from an app whose link has ended it holds like any other. A PATCH `true` while sharing is already paused doesn't change which of the two it is, unless it comes from the app with the link. 409 when nothing is linked |
| GET, PUT, DELETE | `/api/backrooms` | owner only. The account's Backrooms link. The Mac app PUTs `{base, token, username, paused}` after it pairs or pauses sharing, so every device on the account shows in Backrooms. Only the server's owner account may PUT (anyone who runs the server can read what it stores); a person's account gets 403. The server asks the Backrooms about a link it doesn't hold yet: 409, and the link it holds stays, when that one has ended (disconnected, or another device connected since); sent with `"paused": true` it still pauses that link, like PATCH. The Mac app sends it for the owner account only, and without asking only to this computer's own server. It asks first, once per server and account, for an HTTPS server or a home-network IP address over plain HTTP (private IPv4, Tailscale's 100.64/10, IPv6 fc00::/7); it never sends it over plain HTTP to a hostname or a public address. On a server that is not this computer's own it pauses and resumes with PATCH, so the token isn't sent again (a server from before 0.6.0 can't be told that way: there a pause sends DELETE, as it does on a server that may not have the link). A link or a pause that got no answer is sent again every 10 seconds, a pause also when the app's own link has ended meanwhile. DELETE removes the server's copy; with `?linked=<SHA-256 of a link's token, in hex>`, which Disconnect in the Mac app sends, only when it is that link, so the link of a computer that connected since stays. `DELETE /api/backrooms?end=1` also ends the link in the Backrooms, so the copy in the Mac app stops working too, and adds `"ended": bool` to the answer (false: the Backrooms didn't answer, so the person has to finish under Connected Apps there). At every start the server removes the links stored for accounts other than the owner's (links from before only the owner could PUT), and logs how many. GET returns `{connected, username, paused, can_pause: true}`, never the token. |
| POST | `/api/backrooms/now` | owner only. Body `{"now": {video_id, title, artist?, album?, position_ms, duration_ms?, paused} \| null, "book"?, "page"?}`. What this device plays (`null`: nothing, or the `book`, [below](#audiobooks-and-podcasts)); a web page adds any value of its own as `page`, so that two tabs count as two devices. The server checks privacy rules, passes on only changes, and keeps a playing song alive in Backrooms until its end. A paused song ends the one the same device said it plays, and is not passed on while another device on the account plays a different one. Returns `{"shared": bool}`. |
| POST | `/api/my/import` | people only. Start a library import from an account export (Spotify, Apple Music, Google Takeout): the zip as the raw body with `Content-Type: application/zip` (4 GB cap), or JSON `{"files": {"path/in/export": "text"}, "raw"?: {"path": "base64"}, "zips"?: {"path/in/export.zip": "base64"}}` picked out of a folder (`raw` carries files whose exact bytes matter, such as the Music app's UTF-16 text export; `zips` carries zips inside an unpacked export, such as Apple's `Tracks.json.zip`). 201 with the import below; 400 when no library is found; 409 while one runs. Formats: `docs/import-formats.md`. |
| GET | `/api/my/import` | people only. The latest import or `null`: `{id, service, state: matching\|done\|failed, error, total, done, playlists, songs, likes, artists: {total, done, matched, added}, history: {plays, added}, missed: [label], missed_count}` (`history`: listening-history plays read from a Spotify export and how many were new). An import survives a server restart; importing the same export again adds only what is new. |

### Feed sources
`sources` in the owner's `/api/status` says whether each place the feed is built from answers:
```json
{"name": "spotify", "ok": false, "last_ok": 1797905572.4, "last_error": "HTTPError: 403 …", "last_error_at": 1797909172.9, "items": 0}
```
- `ok` is `null` when a source has not been asked since the server started, or only answered from a cache.
- `items` is how many items its last answer held. A source that fails twice in a row, or keeps answering with nothing, is `ok: false`. `last_error` stays after it recovers, so a passing fault can still be read.
- Upstream: `youtube-radio`, `youtube-artists`, `youtube-search`, `youtube-home`, `youtube-explore`, `youtube-moods`, `youtube-charts`, `youtube-visitor-home`, `youtube-play-reports`, `spotify`, `soundcloud`. On this server: `history`, `likes`, `library`, `taste-picks`, `spotify-history`.
- The server log has one line when a source stops working and one when it works again.

### Events feed the Genius algorithm
- Send `play` when a song starts.
- Send `skip` only when the listener moves on before **30 s** (Spotify's rule). A listen past 30 s is never a skip.
- Send `finish` when it ends naturally, or after 90% of it.
- Send `like`, `unlike` and `dislike` from the UI. A `dislike` is "Don't recommend this": from the next answer on, the song and other uploads of it are left out of the feed, radio and Autoplay, and a liked song is no longer liked. It stays in playlists, search and history. The last word on a song counts for all its uploads.
- Include the whole Track, so the feed can show titles and covers without another lookup.

Genius tunes itself: after 3 new listening events (plays included), the owner's feed rebuilds in the background, so the next open is re-ranked and still instant. Otherwise it rebuilds every 30 min, on the next open while it has nothing from YouTube Music in it, or on `?refresh=1`.

### Faster first play
A song's first play needs a YouTube lookup (~3 s). After that it's cached and starts in ~0.2 s.
- The server already looks up the first songs of every feed build and the top 3 search results.
- Clients should call `POST /api/prefetch {"video_ids": [...]}` (up to 10, returns 202 `{queued}`) with the next 2 songs in the queue when a song starts, and with the first songs of a shelf or album the user opens.

### Privacy rule keys
| Kind | `key` | `ref` (optional) |
|---|---|---|
| song | video_id | |
| artist | the artist's name (normalised on the server) | artist_id |
| album | album_id | album title |

## The server's network
YouTube sometimes refuses audio to some networks (403). tapedeck tracks this (`/api/status` → `youtube`). The first refusal runs `TAPEDECK_ON_STREAM_BLOCKED` from the env file (at most once every 2 h), for example a script that notifies you. `tapedeck check-stream` exits 0 when YouTube audio is reachable.

## Autoplay (Spotify-style "keep playing")
When the queue runs out, call `/api/autoplay/{last song}` with `exclude` = the ids already played or queued in this session, append the results, and call it again when those run low. Spotify's own recommendation endpoints are closed to new apps (2024-11-27), so the candidates are YouTube Music's Up Next; the ranking is yours (Genius).

## Audiobooks and podcasts
A person's own books and shows from [Audiobookshelf](https://www.audiobookshelf.org/) 2.26 or newer, played through this server. The server's owner or an admin sets its address, once for everyone; each person signs in with their own Audiobookshelf name and keeps their own place, which is the one Audiobookshelf's apps have. A sign-in is only ever sent to the address it was made at: after the address changes, everyone else is `expired`. Every route is for a signed-in person; agents get 403. Books never reach the listening history, recommendations, friends on this server or the export. They reach the Backrooms only for the kinds (audiobooks, podcasts) that the person lets someone see there.

| Method | Path | Notes |
|---|---|---|
| GET | `/api/audiobookshelf` | `{state: "off"\|"on"\|"expired", username, ready, can_choose, url}`. `expired`: they must sign in again. `ready`: this server has an Audiobookshelf address. `url` is `null` for someone who may not choose it (`can_choose`). |
| PUT | `/api/audiobookshelf` | `{url?, username, password}` → the same. `url` is for the owner and admins only (403). The password is used once and not kept; the server keeps the refresh token it gets, and no route returns it. 400 says what is wrong: the password, an address that is not Audiobookshelf or that redirects, single sign-on only, a version before 2.26. 409: there is no address yet. |
| DELETE | `/api/audiobookshelf` | Forgets the sign-in here and ends it there. The address stays. |
| GET | `/api/books` | `{state, books: [Book], podcasts: [{id, title, author, cover}], episodes: [Book]}`. Books in the middle of being heard come first, then all by title; `episodes` are the ones in the middle of being heard. Not signed in is a `state` with empty lists, not an error. |
| GET | `/api/podcasts/{id}` | A show: `{id, title, author, cover, description, episodes: [Book]}`, newest first. Only episodes downloaded in Audiobookshelf. |
| GET | `/api/books/{id}` | A `Book` with `description`, `year`, `chapters: [{title, start, end}]` and `files: [{start, duration}]`, all in seconds of the whole book. |
| GET | `/api/books/{id}/audio/{n}` | File `n` of `files`, as it is on Audiobookshelf (MP3, M4B, …), with Range. |
| GET | `/api/books/{id}/cover?s=` | A JPEG `s` pixels wide. |
| POST | `/api/books/{id}/place` | `{at, listened?, page?}`: the player is at this second of the book, after `listened` seconds of listening since it last said so. Send it every 15 s while playing, on pause and after a seek, with the same `page` as in `/api/backrooms/now` if that has one. |

`Book`: `{id, title, author, narrator, series, show, published, duration, cover, place: {at, finished, updated} | null}`. An episode of a podcast is a `Book` too: `show` is `{id, title}` and `author` the show's title, and its `id` (`<show>.<episode>`) works in every `/api/books/{id}` route. `cover` is a path on this server; add `&s=<pixels>&t=<token>`.

**Books in the Backrooms.** A device says which book it plays with `POST /api/backrooms/now {"now": null, "book": {media: "book"|"podcast", title, author?, chapter?, position_ms, duration_ms?, rate?, paused}}`, on the same occasions as a song and when another chapter begins or the speed (`rate`) changes. `now` stays `null`, so a server from before this takes it for nothing. 400 when both are given.
- The server first knows from the Backrooms which kinds anyone may see there: `GET /api/integrations/activity`, or the answer to its last report, → `{"accepts": ["music", "book", "podcast"]}`. An answer counts for 30 seconds. Without the kind in it, without an answer, or with a Backrooms from before this (404, 405), nothing about the book is sent, and what the server had up comes down. While the book plays it asks again, so a switch turned on or off in the Backrooms counts within a minute.
- What it sends has the title, the author (for an episode its show), the chapter (not for an episode), the position, the length and `paused`. The id in the person's library is never sent. Rules for hidden music don't apply to books; **Pause sharing** does.
- A playing book is kept alive like a song, but only for 10 minutes after the last word from its player (this route or `/place`): it lasts for hours, and a phone can lose its power in the middle. Only the device that reported the book counts: the same sign-in, `User-Agent` and `page`. After those 10 minutes it has to be reported here again.
- The desktop app does the same by itself, and tells its server with the same `book` in `/api/social/now`, so that a song paused on another device doesn't take the book's place. Friends on this server never see it.

502 means Audiobookshelf did not answer; for the next 5 seconds it is not asked again. 409 means its sign-in ended; it is never a 401, which would mean Tapedeck's own.

## Friends, shared playlists and jams
All of these are for a signed-in person; the agent token gets 403. They work between the accounts of one server. The owner account, once linked to the Backrooms, also reaches friends who run their own server; until the Backrooms has the routes for it, those calls say `unsupported` (502) and the rest keeps working. Nobody sees what you play until you turn that on.

### Shapes

`Person` `{"name": "Sara", "username": "sara"|null, "avatar": "<url>"|null}`. `avatar` null: draw the first letter. Backrooms photos are encrypted to its members, so Backrooms people always have `avatar: null`.

`Track` is the normal Track object (docs/api.md), without file paths. In lists of songs it carries `owned`/`liked` for **you**, never for the other person.

### Friends are listening to

`GET /api/social/friends`
```json
{"friends": [
   {"id": "server:sara", "source": "server", "name": "Sara", "username": "sara", "avatar": null,
    "playing": true, "track": {Track}, "position_ms": 61000, "duration_ms": 214000, "at": 1797900000.0,
    "listen_along": false, "invite": "K7QMZ2XH4PNA"}],
 "sharing": {"server": true, "backrooms": false},
 "people": 2,
 "backrooms": "ok"}
```
- Order: playing first, then newest. `at` is unix seconds: when the song started (playing) or was last played. Show "2 hr" from it. A paused song counts as last played.
- `position_ms` is right at the moment of the answer. Only when `playing`.
- `source` is `server` or `backrooms`; ids are `backrooms:<username>` there.
- `invite`: a jam code when this person has invited you to the jam they are in, else null.
- `listen_along`: a Backrooms friend you may follow live: `POST /api/social/follow {"id": "backrooms:alice"}` → `{"host", "token", "origin"}`, the same three values as the existing `#/listen-along/<host>?token=&origin=` link. 404 when they stopped playing, 403 when they don't allow it.
- `sharing.server`: your own switch. `sharing.backrooms`: linked and not paused. **Pausing the Backrooms link on the owner account hides that person on the server too.**
- `people`: how many other accounts this server has. `backrooms`: `ok` | `not_linked` | `in_app` | `unsupported` | `unreachable`.
- Poll every 30 s while the list is on screen. The server caches the Backrooms part for 15 s.

Empty state (`friends: []`), in this order: `people == 0` and `backrooms == "not_linked"` → "No friends here yet", offer to connect the Backrooms. Otherwise "Nobody is sharing what they play right now".

`GET|PUT /api/social/settings` → `{"share_listening": false}`. PUT takes the same body.

`POST /api/social/now {"now": Now|null, "book"?}` → `{"shared": bool}`. Says what this device plays, for people on this server. `Now` is the body of `/api/backrooms/now`: `{video_id, title, artist, album, cover?, position_ms, duration_ms, paused}`. Send it on start, pause, resume, seek and stop, **not** on a timer: the server counts the position on by itself until the song ends. `book` ([Audiobooks and podcasts](#audiobooks-and-podcasts)) is never shown to anyone here.
- **The web player and the iPhone app keep sending `/api/backrooms/now`**, which now feeds both, also without a Backrooms link. The desktop app publishes to Backrooms by itself, so it must send **`/api/social/now`**, or the song would be published twice.

Privacy: a song, artist or album hidden from agents is never shown to anyone. Rules are checked again on every read, so a rule added mid-song takes the song down. When a rule cannot be checked, or not in time because YouTube Music is slow, the song is treated as private in that answer. What played while the Backrooms link was paused stays private after it resumes. The row then falls back to that person's last song that may be shown, or is left out.

`GET /api/social/people` → `[{"id": "sara", ...Person}]`: the other accounts on this server, to share with or invite.

### Sharing a playlist

Only Tapedeck's own playlists (`td-…`), only by their owner.

`GET /api/social/playlists/{pid}/share` (owner)
```json
{"link": {"code": "…22 chars…", "path": "/#/shared/<code>"}|null,
 "invite": {"code": "…", "path": "/#/shared/<code>", "expires": 1798500000.0}|null,
 "people": [{"id": "sara", ...Person, "role": "editor"|"viewer"}],
 "backrooms": {"state": "ok"|"not_linked"|"in_app", "url": "https://thebackrooms.app/listen/playlist/<code>"|null, "friends": ["alice"]|null},
 "left_out": 1}
```
`left_out`: songs hidden by your privacy rules. They are left out for everybody else. Say so.

| Call | Does |
|---|---|
| `POST …/share {"role": "viewer"}` | Makes (or returns) the link: open, play, save a copy. Lives until you stop sharing |
| `POST …/share {"role": "editor"}` | Makes (or returns) the invite to edit together. Expires after **7 days** (Spotify's rule), counted from the last time it was asked for |
| `POST …/share {"to": "backrooms", "friends": ["alice"]\|null}` | Sends a copy of the list to Backrooms. `null`: anyone in your Backrooms with the link. The server sends the new version when the list changes. 409 not linked, 502 not supported yet or no answer |
| `PUT …/people/{id} {"role": …}` / `DELETE …/people/{id}` | Share with, change or remove one person on this server. Taking editing away from someone also ends the invite to edit (`invite` is null), so they can't use it to come back; the next one has a new code |
| `DELETE …/share` | **Stop sharing**: every link dies, everyone loses it, the Backrooms copy is deleted. Copies people saved stay theirs |

All of them answer the share object above. `backrooms.state` says whether you are linked; whether the Backrooms can take it yet is `backrooms` in `GET /api/social/friends` (`unsupported`: hide the button). Build a full link as `<server address the person uses>` + `path`.

**The other side.** A code that starts with `br-` came through the Backrooms; the routes are the same.
- `GET /api/social/shared/{code}` → `{"code", "playlist_id"|null, "name", "by": Person, "role": "viewer"|"editor", "mine": bool, "joined": bool, "count", "tracks": [Track], "source"}`. `joined`: you already have what this code gives (someone who only listens to the list has not joined an invite to edit). 404 `This playlist is no longer shared` for a wrong, stopped or expired code (all three look the same).
- `POST /api/social/shared/{code}/copy` → 201 `{"id", "name"}`: your own copy. Later changes do not reach it.
- `POST /api/social/shared/{code}/join` → `{"playlist_id", "role"}`: keeps the live playlist in your library (and, with an editor code, lets you edit). 409 for `br-` codes: save a copy instead.
- `POST /api/social/playlists/{pid}/copy` → 201 `{"id", "name"}`: the same for a playlist already in your library.
- `DELETE /api/social/playlists/{pid}/membership`: take a playlist shared with you out of your library.

`GET /api/social/playlists` → `{"with_me": [{"id"|null, "code"|null, "name", "count", "by": Person, "role", "source", "covers": [url]}]}`. Rows with an `id` open at `/api/my/playlists/{id}`; rows from the Backrooms have only a `code` and open at `/api/social/shared/{code}`.

**A joined playlist uses the routes you already have**: `GET /api/my/playlists/{pid}` works for members and adds `"role": "owner"|"editor"|"viewer"`, `"by": Person`, `"shared": bool`, and on each item `"added_by": Person|null` (null: the owner, or before sharing). Editors may `POST /api/playlists/{pid}/items`, and `PUT`/`DELETE …/items/{id}` (add, reorder, remove). Rename, delete and share stay with the owner: 404. A viewer's edit is 403.

### Jams

Up to **32** people. **The source of truth is the Tapedeck server the host is signed in to.** It holds the queue, whose turn it is and the clock, and moves to the next song by itself. Clients only play what it says.

```json
{"id": "jam-…", "rev": 12, "state": "live", "reason": null, "source": "server",
 "name": "Sara's Jam", "me": "p2", "role": "guest", "can_control": true, "guest_control": true,
 "people": [{"id": "p1", ...Person, "role": "host", "connected": true}],
 "queue": [{"id": 7, "track": {Track}, "added_by": {"id": "p1", ...Person}|null}],
 "index": 0, "paused": false, "position_ms": 61000, "server_now_ms": 1797900000000,
 "host_away": false,
 "invite": {"code": "K7QMZ2XH4PNA", "path": "/#/jam/K7QMZ2XH4PNA", "url": null}}
```
`index` is -1 with an empty queue. `added_by: null` means Autoplay added it. `invite.url` is the Backrooms link, once made.

| Call | |
|---|---|
| `GET /api/jams` | `{"jam": State\|null, "invites": [{"code", "name", "host": Person, "people": 3}]}`. Ask at start and every 30 s: a jam survives a reload and a server restart. Go on with the `jam` of the first answer when nothing plays on this device and no link is being opened. Any other time offer it and don't start it: it was begun on another device |
| `POST /api/jams {"queue": [Track], "index", "position_ms", "paused"}` | 201 State. Your current queue becomes the jam's. Songs you hide from agents stay out: `left_out` in this one answer says how many, and a hidden song that is playing makes way for the next. 409 if you are already in one. The song you are playing is the one that plays: don't reload it |
| `POST /api/jams/join {"code"}` | State. 404 over or wrong code, 409 full or you are in another jam |
| `POST /api/jams/{id}/invite {"people": ["sara"]}` | People on this server see it in `invites` and on your friends row. Someone the host removed can only come back when the host invites them: 403 for anyone else who tries |
| `POST /api/jams/{id}/invite {"to": "backrooms"}` | Opens the jam to Backrooms friends; the State then has `invite.url`. 409 not linked, 502 not supported yet |
| `GET /api/jams/{id}?rev=12&wait=25` | Long poll: answers at once when `rev` differs, else after `wait` s (max 25). **This is also your heartbeat.** 404 you are not in it |
| `POST /api/jams/{id}/act {"type": …}` | State after the change |
| `POST /api/jams/{id}/leave` | `{"ended": bool}`. **When the host leaves, the jam ends for everyone** (Spotify's rule) |

Actions: `add {"tracks": [Track], "next": false}`, `remove {"item"}`, `move {"item", "to"}`, `play {"item"}`, `play_now {"tracks": [Track]}`, `pause`, `resume`, `seek {"position_ms"}`, `next`, `previous`, `ended {"item"}`, and host only: `guest_control {"on": bool}`, `kick {"person": "p2"}`.
- `guest_control` is Spotify's "Let others change what's playing", on by default. Off: guests can only `add` (without `next`), and `remove` songs they added. Anything else is 403.
- Adding only songs you hide from agents: 400 with a sentence. In a longer list they are skipped.
- `item` is the queue item's `id`, never a position, so two people pressing Next at once skip one song: send `next {"item": <the one playing>}`; an item that is no longer playing is ignored.
- Send `ended {"item"}` when your audio element ends. The first one moves everybody on. Without it the server moves on 1.5 s after the song's length.
- Added songs play before the rest of the host's own list. `play_now` keeps what people queued and replaces that list. Queue at most 500 songs, 32 people. When one song or none is left, the server adds what Autoplay would play for the host. For a host with an encrypted history it waits until their own app asks for the jam, because only that can open what they turned down.

**Staying in sync.** `position_ms` is right at `server_now_ms`. Keep the smallest `local clock - server_now_ms` you have seen; target = `position_ms + (now - offset - server_now_ms)` while not paused. Compare each second:
- off by more than 2.5 s (the existing Listen Along limit), or just loaded, or resumed: seek to the target;
- off by 0.25 to 2.5 s: play at 1.04× or 0.96× until within 0.08 s, then 1×. A client that cannot change speed seeks above 1 s;
- less: leave it.

**When things drop.**
- A client that stops polling for 40 s shows `connected: false`; after 5 min it is taken out. Poll again within that time and nothing is lost.
- Host not polling for 40 s: `host_away: true`, music goes on. After 5 min: `state: "ended", reason: "host_lost"`.
- Ended jams answer `state: "ended"` with `reason` `host_left` | `host_lost` | `removed` for 10 min, then 404. Someone removed gets that and nothing else: empty `queue` and `people`, `invite: null`. On ended: stop following, keep the song playing locally, say why once.
- No answer from the server, or a 502 (a jam from the Backrooms, just after your server started): keep playing the queue you have, retry with 1, 2, 4… 15 s, then follow the State again.
- Server restart: jams are stored; they carry on where they were.

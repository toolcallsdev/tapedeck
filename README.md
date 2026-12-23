<div align="center">

<img src="src/tapedeck/web/icon-512.png" width="88" alt="tapedeck icon">

# tapedeck

**Search any song, play it ad-free, and keep it in your own music library.**<br>
A free, open-source music app for Mac, Windows, Linux, iPhone, and the web, backed by a self-hosted server for YouTube Music, Spotify, and Navidrome. No Google, Spotify, or Apple account needed.

<p>
  <a href="https://gettapedeck.pages.dev/#download"><strong>Download</strong></a> ·
  <a href="https://gettapedeck.pages.dev">Website</a> ·
  <a href="ios/README.md">iPhone App</a> ·
  <a href="#run-it-as-a-server">Docker &amp; Server</a> ·
  <a href="docs/api.md">API Docs</a>
</p>

<p>
  <a href="https://github.com/toolcallsdev/tapedeck/releases/latest"><img src="https://img.shields.io/github/v/release/toolcallsdev/tapedeck?label=desktop&color=5FD4A8&style=flat-square" alt="Latest desktop release"></a>
  <a href="https://www.python.org/"><img src="https://img.shields.io/badge/python-3.11%2B-3776AB?logo=python&logoColor=white&style=flat-square" alt="Python 3.11+"></a>
  <a href="#docker"><img src="https://img.shields.io/badge/docker-ghcr.io-2496ED?logo=docker&logoColor=white&style=flat-square" alt="Docker image on GHCR"></a>
  <a href="#connect-an-ai-agent-mcp"><img src="https://img.shields.io/badge/MCP-server-18181B?style=flat-square" alt="MCP server"></a>
  <a href="https://www.navidrome.org/"><img src="https://img.shields.io/badge/Navidrome-compatible-0084FF?style=flat-square" alt="Navidrome compatible"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-2F855A?style=flat-square" alt="GPL-3.0-or-later license"></a>
</p>

<br>

[![A 15-second film of the tapedeck app: setup, Discover, search, and the phone layout](docs/screenshots/film.webp)](https://gettapedeck.pages.dev)

<sub>Click the preview to watch with sound on <a href="https://gettapedeck.pages.dev">gettapedeck.pages.dev</a>.</sub>

</div>

---

tapedeck works like Sonarr or Lidarr for single songs, albums, and playlists you pick yourself. Search the YouTube Music catalog or paste a playlist link from Spotify, Apple Music, or YouTube Music. Play songs right away through your own server. When you want to keep a track, tapedeck saves a tagged `.m4a` with cover art into the folder your [Navidrome](https://www.navidrome.org/) server reads, so it shows up in every Subsonic app you use.

It needs no Google account, no Spotify account, and no API keys. It reads only public pages and endpoints.

## Get tapedeck

<a id="mac-app"></a>

Each desktop app bundles its own local server, so you install one app and start listening.

| Platform | Requirements | Download | Notes |
|---|---|---|---|
| **Mac** | macOS 13+, Apple silicon & Intel | [**Download `.dmg`**](https://gettapedeck.pages.dev/download/mac) | Built-in server, auto-updates, media keys, speaker picker, Tailscale remote setup |
| **Windows** *(Preview)* | 64-bit Windows 10 or 11 | [**Installer `.exe`**](https://gettapedeck.pages.dev/download/windows) · [Portable `.zip`](https://gettapedeck.pages.dev/download/windows-zip) | Installs per-user (no admin password), built-in server, auto-updates |
| **Linux** *(Preview)* | 64-bit x86_64 | [**Download `.tar.gz`**](https://gettapedeck.pages.dev/download/linux) | Built-in server runs as a `systemd` user service, auto-updates |
| **iPhone** *(Early)* | iOS 17+ (Liquid Glass on iOS 26.1+) | [**Build with Xcode**](ios/README.md) | Native Swift app, offline downloads, QR sign-in, synced lyrics |
| **Chromebook** *(Preview)* | 64-bit ChromeOS (Intel & ARM) | [**Setup guide**](https://gettapedeck.pages.dev/#chromebook) | Runs locally in ChromeOS Linux and installs as a Chrome app |
| **Home Server** | Docker or Python 3.11+ | [**Docker**](#docker) · [**Python CLI**](#quick-start) | Web UI / PWA, HTTP/1.1 API, Navidrome downloads, MCP server |

<details>
<summary><strong>First-launch notes (Mac, Windows, Chromebook)</strong></summary>

<br>

- **Mac:** Open the DMG and drag Tapedeck to Applications. The app is not signed by Apple yet, so macOS blocks the first launch. Open **System Settings > Privacy & Security** and click **Open Anyway**. First launch creates your login and walks through a short tour.
- **Windows:** Run the installer, or unpack the portable zip and open `tapedeck-player.exe`. On Windows 11 with Smart App Control turned on, Windows blocks unsigned apps with no "Run anyway" option, so Tapedeck cannot run there yet.
- **Chromebook:** <a id="chromebook-setup"></a>Turn on **Linux development environment** in ChromeOS Settings (**About ChromeOS > Developers**), then run this in Terminal:
  ```sh
  curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh
  ```
  Terminal prints a one-time setup code and opens Tapedeck in Chrome. Next time, open **Start Tapedeck** from your launcher. To uninstall while keeping your music and history, pass `--uninstall`:
  ```sh
  curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh -s -- --uninstall
  ```

</details>

## What it does

### Discover and play without ads

![tapedeck Discover page with Quick picks, artist mixes, and the player queue](site/assets/discover.webp)

- **Full YouTube Music catalog.** Search songs, albums, and artists from the desktop app, iPhone app, web UI, or terminal.
- **Proxied audio streaming.** Your server forwards audio bytes as they arrive, so songs start before the full file downloads and your phone never talks to Google. Range requests work for seeking.
- **Genius personal feed, with no account.** Pick a few artists on day one. After that, tapedeck learns from what you finish, like, and skip. Shelves include Quick picks, Listen again, artist mixes, Because you played, New to you, and new releases.
- **Autoplay, repeat, and sleep timer.** When your queue ends, autoplay picks songs that fit using the same Genius ranker. Toggle repeat (off, all, one) or set a sleep timer from the player.
- **Synced lyrics.** Pulled from YouTube Music and [LRCLIB](https://lrclib.net/), highlighted line by line when timings exist and shown as plain text when they do not.
- **Desktop controls.** Media keys, headphone buttons and the system's media panel on macOS, Windows and Linux, a speaker picker, and a volume slider. The song pauses when your headphones disconnect.

### Playlists, imports, and listening stats

<table>
  <tr>
    <td width="50%">
      <img src="site/assets/playlists.webp" alt="Importing a 201-song playlist into tapedeck">
      <br>
      <sub><strong>Bring your playlists.</strong> Paste a YouTube Music, Spotify, or Apple Music link, or import a full account export.</sub>
    </td>
    <td width="50%">
      <img src="site/assets/profile.webp" alt="tapedeck Profile page with weekly listening minutes, streak, top artists, top songs, and playlists">
      <br>
      <sub><strong>Your Profile and stats.</strong> Weekly minutes, listening streaks, top artists, top songs, and imported Spotify history.</sub>
    </td>
  </tr>
</table>

- **Import playlists and libraries.** Paste a public YouTube Music, Spotify, or Apple Music playlist link and tapedeck rebuilds it in order. You can also import full library exports and Spotify listening history.
- **Simple playlist management.** Press `+` on any song to add it to a playlist, or hold to remove it.
- **Download into Navidrome.** Save AAC `.m4a` files in `Artist/Album/NN Title.m4a` with tags and cover art and no re-encode. Set the `NAVIDROME_*` variables to trigger a rescan after each download or undo.
- **Undo any download.** tapedeck records every job and the files it wrote. `tapedeck undo JOB` deletes those files and cleans up empty album or artist folders.

### Audiobooks and podcasts from your Audiobookshelf

- **Your books in the same library and player.** Connect your own [Audiobookshelf](https://www.audiobookshelf.org/) server (2.26 or newer) in **Settings > Audiobooks and podcasts**. Your books and shows appear in Your Library.
- **One place in every app.** Stop here and go on in Audiobookshelf's own app, or the other way round. Each person signs in with their own Audiobookshelf name.
- **A player for books.** Chapters, back 15 and forward 30 seconds, playback speed, and a sleep timer that can stop at the end of the chapter.
- **Kept apart from your music.** Books never reach your listening history, recommendations, friends, or AI agents.

In the web UI and the desktop apps. The iPhone app does not show them yet.

### Listen on your phone, at home or away

<table>
  <tr>
    <td width="54%" valign="top">
      <img src="site/assets/anywhere.webp" alt="Listen anywhere Tailscale setup window with QR code">
      <br>
      <sub><strong>Listen anywhere.</strong> The Mac app walks through Tailscale setup and displays a QR code for your phone.</sub>
    </td>
    <td width="23%" valign="top" align="center">
      <img src="site/assets/iphone-discover.webp" alt="tapedeck iPhone app Discover screen">
      <br>
      <sub><strong>iPhone Discover</strong></sub>
    </td>
    <td width="23%" valign="top" align="center">
      <img src="site/assets/iphone-queue.webp" alt="tapedeck iPhone app Up next queue">
      <br>
      <sub><strong>Up next queue</strong></sub>
    </td>
  </tr>
</table>

- **Native iPhone app.** Built in Swift with Liquid Glass on iOS 26.1+, synced lyrics, an Up next queue, offline downloads, and one-time QR code sign-in from the desktop app (**System > Phone > Pair a phone**). See the [iPhone build guide](ios/README.md).
- **Installable web UI (PWA).** Plain HTML and JavaScript with no build step: Home, Search, Your Library, a full-screen player with lyrics, Wrapped, Friends, Settings, and Manage server. Open your server in Safari or Chrome and add it to your Home Screen.
- **Multi-user home accounts.** Each person gets their own login, listening history, likes, playlists, and Genius feed while sharing the downloaded library.
- **Plain HTTP/1.1 API.** Build your own client apps, even for older devices like iOS 13. See [`docs/api.md`](docs/api.md).

## Run it as a server

### Docker

```sh
docker run -d --name tapedeck -p 4540:4540 \
  -v tapedeck-data:/data -v /path/to/your/music:/music \
  ghcr.io/toolcallsdev/tapedeck:0.6.0
```

The container runs as uid `1000`, so make `/path/to/your/music` writable by that user. On first start, it generates random owner and agent tokens inside `/data` and prints a one-time setup code in the logs:

```sh
docker logs tapedeck
# First-run setup code: XXXX-XXXX-XXXX
```

Open `http://<your-server>:4540` from a browser on your LAN or tailnet to create the owner login with that code. Setup closes once an owner login exists. To print the agent token for MCP:

```sh
docker exec tapedeck tapedeck token --show agent
```

### Quick start

You need Python 3.11 or newer, [uv](https://docs.astral.sh/uv/), and [Deno](https://deno.com/) or Node.js 22+ (`yt-dlp` uses one of them to solve YouTube's JavaScript challenge). For terminal playback, install `mpv` or `ffmpeg` (without them, `tapedeck play --url` prints the audio URL).

```sh
# 1. Install the CLI
uv tool install git+https://github.com/toolcallsdev/tapedeck

# 2. Configure your Navidrome music folder
mkdir -p ~/.config/tapedeck
curl -o ~/.config/tapedeck/env https://raw.githubusercontent.com/toolcallsdev/tapedeck/main/deploy/tapedeck.env.example
chmod 600 ~/.config/tapedeck/env
$EDITOR ~/.config/tapedeck/env          # set TAPEDECK_LIBRARY

# 3. Search, play, and download from the terminal
tapedeck search "<artist> <song title>"
tapedeck play 1
tapedeck get 1
```

To run the web UI, HTTP API, and MCP server:

```sh
tapedeck token --init                   # writes owner and agent tokens to ~/.config/tapedeck/env
tapedeck account password owner         # sets the owner's web login
tapedeck serve                          # listens on 0.0.0.0:4540
```

Open `http://<your-server>:4540` and sign in. Keep the server on your LAN or a VPN such as Tailscale, or pass `--host 127.0.0.1`. On macOS, [`deploy/com.tapedeck.server.plist`](deploy/com.tapedeck.server.plist) runs the server as a `launchd` agent (update the home folder paths in the file first).

## Connect an AI agent (MCP)

tapedeck serves [Model Context Protocol](https://modelcontextprotocol.io/) over Streamable HTTP at `/mcp`. Agents receive the privacy-filtered view.

```sh
tapedeck token --show agent
claude mcp add --transport http tapedeck http://<your-server>:4540/mcp \
  --header "Authorization: Bearer <agent token>"
```

- **Tools:** `search_music`, `genius_feed`, `taste`, `library`, `album`, `artist`, `radio`, `download`, `downloads_status`, `undo_download`, and `my_permissions`.
- **Permissions and privacy:** Turn agent downloads, library access, and other capabilities on or off from **Settings › What AI agents may do** in the web UI. Hide any song, artist, or album and agents will not see it in your library, feed, likes, taste, download history, or autoplay results built from it. Public catalog search stays unfiltered so empty results do not leak what you hid.
- **Keep the owner token private.** Never give an agent `TAPEDECK_OWNER_TOKEN`.

## Reference

<details>
<summary><strong>Command line</strong></summary>

<br>

| Command | What it does |
|---|---|
| `tapedeck search QUERY [--albums]` | Search YouTube Music. Results are numbered for the next command. |
| `tapedeck search --spotify LINK` | List a Spotify playlist, album, or track matched to YouTube Music. |
| `tapedeck play REF… [--url]` | Play audio, or print the stream URL. |
| `tapedeck get REF… [--scan]` | Download into `TAPEDECK_LIBRARY`. `import` is an alias. |
| `tapedeck status [-n N]` | Show recent downloads. |
| `tapedeck undo JOB` | Delete every file a download job wrote. |
| `tapedeck serve [--host] [--port]` | Run the web UI, HTTP API, and MCP endpoint (default port `4540`). |
| `tapedeck token --init \| --show owner\|agent` | Create or print API tokens. |
| `tapedeck account add\|password\|list\|remove NAME` | Manage logins for people in your home. The web app does this too, under **Manage server**. |
| `tapedeck hide\|unhide\|private` | Manage songs, artists, and albums hidden from agents. |
| `tapedeck check-stream` | Exit `0` if YouTube audio is reachable from this network. |

A `REF` is a result number from your last search, a YouTube Music ID or link, or a Spotify link.

</details>

<details>
<summary><strong>Configuration (environment variables)</strong></summary>

<br>

tapedeck reads environment variables and `~/.config/tapedeck/env` (shell environment variables take precedence). See [`deploy/tapedeck.env.example`](deploy/tapedeck.env.example).

| Variable | Default | Purpose |
|---|---|---|
| `TAPEDECK_LIBRARY` | *(required for downloads)* | Music folder your Navidrome server reads |
| `TAPEDECK_DATA` | `~/.local/share/tapedeck` | SQLite database and caches |
| `TAPEDECK_PORT` | `4540` | Port for `tapedeck serve` (set in the shell environment) |
| `TAPEDECK_SLEEP` | `3-8` | Seconds to wait between downloads in a batch |
| `TAPEDECK_SETUP` | unset | Set to `open` on headless/Docker installs to enable first-run setup code flow |
| `TAPEDECK_BEHIND_TAILSCALE_SERVE` | unset | Set to `1` behind Tailscale Serve/Funnel so rate limits trust `X-Forwarded-For` on loopback |
| `TAPEDECK_PROXY` | none | HTTP proxy for YouTube and Spotify traffic, e.g. `http://127.0.0.1:8080` |
| `TAPEDECK_ON_STREAM_BLOCKED` | none | Command to run when YouTube refuses audio (at most once every 2 h) |
| `TAPEDECK_BACKROOMS_DEV` | none | `1` points Backrooms links at `http://127.0.0.1:<port>` for local testing only |
| `NAVIDROME_URL`, `NAVIDROME_USER`, `NAVIDROME_PASSWORD` | none | Trigger a Navidrome library rescan after downloads and undos |

</details>

<details>
<summary><strong>How it works &amp; what leaves your server</strong></summary>

<br>

| Part | Built on |
|---|---|
| Catalog, radios, artist pages | [ytmusicapi](https://github.com/sigma67/ytmusicapi) (anonymous) |
| Audio streams and downloads | [yt-dlp](https://github.com/yt-dlp/yt-dlp) (AAC format 140) |
| Spotify import | Spotify's public embed pages |
| Tags and cover art | [mutagen](https://github.com/quodlibet/mutagen) |
| Lyrics | YouTube Music and [LRCLIB](https://lrclib.net/) |
| HTTP API, web UI, MCP | [Starlette](https://www.starlette.io/), [uvicorn](https://www.uvicorn.org/), [MCP Python SDK](https://github.com/modelcontextprotocol/python-sdk) |
| Recommendations | YouTube Music radios, plus Spotify and SoundCloud search for related songs |
| Storage | One SQLite file (WAL mode) |

**What leaves your server:** tapedeck sends no telemetry. To fetch music it talks to YouTube Music, Spotify's public pages, SoundCloud, and LRCLIB. If you connect an Audiobookshelf server, it talks to that one. For Genius, it reports the owner's plays to YouTube Music under one saved anonymous visitor ID (`<data>/visitor_id`), so YouTube Music's home shelves learn your taste with no Google account. Hidden songs, plays by other accounts, and plays by agents are never reported. Delete `<data>/visitor_id` to start fresh.

</details>

## Development

```sh
git clone https://github.com/toolcallsdev/tapedeck && cd tapedeck
uv sync
uv run pytest
```

## Limits

- Spotify shows only the first 100 tracks of a playlist on its public page. Your Liked Songs are private, so copy them to a public playlist or use an account export.
- YouTube blocks audio on some data-center or VPN networks. Run `tapedeck check-stream` to test yours.
- YouTube changes its player code often. Keep `yt-dlp` current with `uv tool upgrade tapedeck`.

## Legal

tapedeck is a personal tool for your own server. It does not host, share, or redistribute any music. This repository contains no audio or lyrics. The only cover art in it is the small set of album covers on the desktop app's first welcome screen (see below).

- **Use it only for content you have the right to access.** The terms of YouTube and Spotify apply to how you use their content, and so does the copyright law where you live. In some countries, downloading copyrighted music without permission is illegal. You alone are responsible for how you use tapedeck.
- **No DRM.** tapedeck does not decrypt DRM-protected media and never fetches audio from Spotify. It reads only Spotify's public pages for track names. All audio comes from YouTube Music through [yt-dlp](https://github.com/yt-dlp/yt-dlp).
- **Trademarks.** YouTube and YouTube Music are trademarks of Google LLC. Spotify is a trademark of Spotify AB. Apple Music, iPhone, and Mac are trademarks of Apple Inc. tapedeck is not affiliated with, endorsed by, or sponsored by Google, YouTube, Spotify, Apple, SoundCloud, LRCLIB, or Navidrome. Their names appear only to state what tapedeck works with.
- **No warranty.** tapedeck comes with no warranty, as sections 15 and 16 of the [license](LICENSE) state.
- **Album covers.** The desktop app's welcome screen shows 20 small album covers (`player/desktop/assets/welcome/`), because that screen appears before the server can fetch any. Each cover belongs to its artist, label, or other rights holder. They appear only to show what kind of app Tapedeck is, not to sell or stand in for the albums, and tapedeck has no connection to those artists or labels.
- **Rights holders and takedown requests.** If you think something in this repository infringes your rights, including one of those covers, [open an issue](https://github.com/toolcallsdev/tapedeck/issues) naming the file. It will be removed from the repository and from the next release.

## License

[GPL-3.0-or-later](LICENSE). You may use, modify, and share tapedeck. If you distribute a modified version, you must share its source under the same license.

<div align="center">

<img src="src/tapedeck/web/icon-512.png" width="80" alt="Tapedeck icon">

# Tapedeck

### Your music library, on your own computer.

Search YouTube Music, play without ads, and save the songs you want as tagged files.<br>
Free, open source and self-hosted. No Google, Spotify or Apple account.

<p>
  <a href="https://gettapedeck.pages.dev/#download"><strong>Download</strong></a> &nbsp;·&nbsp;
  <a href="#docker"><strong>Docker</strong></a> &nbsp;·&nbsp;
  <a href="https://gettapedeck.pages.dev">Website</a> &nbsp;·&nbsp;
  <a href="docs/api.md">API</a> &nbsp;·&nbsp;
  <a href="#connect-an-ai-agent-mcp">MCP</a>
</p>

<p>
  <a href="https://github.com/toolcallsdev/tapedeck/releases/latest"><img src="https://img.shields.io/github/v/release/toolcallsdev/tapedeck?label=release&color=5FD4A8&style=flat-square" alt="Latest release"></a>
  <a href="#docker"><img src="https://img.shields.io/badge/docker-ghcr.io-5FD4A8?style=flat-square" alt="Docker image on GHCR"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-5FD4A8?style=flat-square" alt="GPL-3.0-or-later license"></a>
</p>

<img src="docs/images/hero.webp" width="100%" alt="Tapedeck's Home: your library on the left, mixes and quick picks in the middle, and a jam with friends on the right">

</div>

## What you get

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/home.webp" alt="Mixes made for you and quick picks on Tapedeck's Home">
      <h3>Home that learns</h3>
      Pick a few artists on day one. After that it learns from what you finish, like and skip. <strong>Don't recommend this</strong> removes a song at once.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/player.webp" alt="The full-screen player in the colours of the album cover">
      <h3>A player worth looking at</h3>
      Lyrics that follow the song, Up next, a sleep timer and a speaker picker. Media keys and headphone buttons work on Mac, Windows and Linux.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/together.webp" alt="A jam with two friends, and a playlist being shared with people on the server">
      <h3>Listen together</h3>
      Start a jam and everyone hears the same second. Share a playlist to play or to edit together. Everyone on your server has their own login, likes and history.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/wrapped.webp" alt="Four Wrapped cards: top artist, top artists, top songs and the week in one picture">
      <h3>Wrapped, any time</h3>
      Your week, month or year as story cards, whenever you want to look back. Save any card as a picture.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/private.webp" alt="Tapedeck's settings for encrypting your listening history and hiding music from AI agents">
      <h3>Your history is yours</h3>
      Encrypt what you listened to, so only your password opens it. Hide a song, an artist or an album, and AI agents never see it.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/server.webp" alt="The admin page: people, plays, disk space and recent activity">
      <h3>Your files, your server</h3>
      Songs you keep are tagged <code>.m4a</code> files in a folder that <a href="https://www.navidrome.org/">Navidrome</a> and every Subsonic app can read. Add people and choose who may download, import or share.
    </td>
  </tr>
</table>

Bring your music with you: paste a public YouTube Music, Spotify or Apple Music playlist link, or import a full library or Spotify history export. [What's new in 0.6.0](https://github.com/toolcallsdev/tapedeck/releases/tag/v0.6.0)

## Get Tapedeck

<a id="mac-app"></a>

Each desktop app brings its own server, so you install one app and start listening.

| Platform | Requirements | Download | Notes |
|---|---|---|---|
| **Mac** | macOS 13+, Apple silicon & Intel | [**Download `.dmg`**](https://gettapedeck.pages.dev/download/mac) | Built-in server, auto-updates, media keys, speaker picker, Tailscale remote setup |
| **Windows** *(Preview)* | 64-bit Windows 10 or 11 | [**Installer `.exe`**](https://gettapedeck.pages.dev/download/windows) · [Portable `.zip`](https://gettapedeck.pages.dev/download/windows-zip) | Installs per-user (no admin password), built-in server, auto-updates |
| **Linux** *(Preview)* | 64-bit x86_64 | [**Download `.tar.gz`**](https://gettapedeck.pages.dev/download/linux) | Built-in server runs as a `systemd` user service, auto-updates |
| **iPhone** *(Early)* | iOS 17+ (Liquid Glass on iOS 26.1+) | [**Build with Xcode**](ios/README.md) | Native Swift app, offline downloads, QR sign-in, synced lyrics |
| **Chromebook** *(Preview)* | 64-bit ChromeOS (Intel & ARM) | [**Setup guide**](https://gettapedeck.pages.dev/#chromebook) | Runs locally in ChromeOS Linux and installs as a Chrome app |
| **Home Server** | Docker or Python 3.11+ | [**Docker**](#docker) · [**Python CLI**](#quick-start) | Web UI / PWA, HTTP/1.1 API, Navidrome downloads, MCP server |

> [!IMPORTANT]
> The app is not signed by Apple or Microsoft yet. macOS blocks the first launch until you click **Open Anyway**, and Windows 11 with Smart App Control on does not run it at all.

<details>
<summary><strong>First launch, step by step (Mac, Windows, Chromebook)</strong></summary>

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

## Run it as a server

> [!NOTE]
> YouTube refuses audio on some data-center and VPN networks. A home connection works; `tapedeck check-stream` tells you about yours.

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

<details>
<summary><strong>Without Docker: the Python command line</strong></summary>

<a id="quick-start"></a>
<br>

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

</details>

## What it uses, and what leaves your server

| Service | What for | Account needed |
|---|---|---|
| YouTube Music | Search, all audio, lyrics, recommendations | No |
| Spotify, Apple Music | Reading playlist links you paste and exports you import. No audio | No |
| Spotify's public pages, SoundCloud | Finding related songs | No |
| [LRCLIB](https://lrclib.net/) | Lyrics | No |
| [Navidrome](https://www.navidrome.org/) | Optional: plays the files you save in other apps | Your own server |

No telemetry. To play music, your devices only talk to your own server.

One thing to know: so that YouTube Music's own shelves fit your taste without an account, Tapedeck reports **the owner's** plays to YouTube Music under one anonymous visitor ID. Songs you hide, other people's plays and plays by agents are never reported. Turn it off or get a new ID under **Settings › Recommendations**.

## What is not finished

- **Windows, Linux and Chromebook** are previews.
- **iPhone:** you build the app with Xcode. It is not in the App Store.
- Spotify shows only the first 100 songs of a playlist on its public page. Liked Songs are private: copy them to a public playlist or use an account export.
- YouTube changes its player often. Keep `yt-dlp` current with `uv tool upgrade tapedeck`.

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
| `NAVIDROME_URL`, `NAVIDROME_USER`, `NAVIDROME_PASSWORD` | none | Trigger a Navidrome library rescan after downloads and undos |

</details>

<details>
<summary><strong>How it is built</strong></summary>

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

</details>

## Development

```sh
git clone https://github.com/toolcallsdev/tapedeck && cd tapedeck
uv sync
uv run pytest
```

Found a bug or miss something? [Open an issue](https://github.com/toolcallsdev/tapedeck/issues). If Tapedeck is useful to you, a star helps other people find it.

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

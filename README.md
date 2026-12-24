<div align="center">

<img src="docs/images/icon.webp" width="80" alt="Tapedeck icon">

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

<img src="docs/images/hero.webp" width="100%" alt="Tapedeck's Home: your library on the left, playlists and mixes in the middle, and a jam with two friends on the right">

<a href="https://gettapedeck.pages.dev/#film"><img src="docs/images/film.webp" width="100%" alt="From the film: the windows of a building at night light up, spell JAM and move with the music. Everyone hears the same second."></a>

<a href="https://gettapedeck.pages.dev/#film"><strong>Watch the 15-second film with sound</strong></a>

</div>

## What you get

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/home.webp" alt="Quick picks and recently played songs on Tapedeck's Home">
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
      <img src="docs/images/together.webp" alt="A jam with two friends, and a playlist shared with two people on the server">
      <h3>Listen together</h3>
      Start a jam and everyone hears the same second. Share a playlist to play or to edit together. Everyone on your server has their own login, likes and history.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/wrapped.webp" alt="Four Wrapped cards: top artist, top artists, top songs and the month in one picture">
      <h3>Wrapped, any time</h3>
      Your week, month or year as story cards, whenever you want to look back. Save any card as a picture.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/private.webp" alt="Tapedeck's settings for encrypting your listening history and hiding music from AI agents">
      <h3>Your history is yours</h3>
      Turn on encryption and only your password opens what you listened to. Forget it and that history is gone (<a href="docs/api.md#encrypted-listening-history">how it works</a>). Songs, artists and albums you hide stay out of what friends and AI agents see of your listening.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/server.webp" alt="The admin page: people, plays, who is listening and recent activity">
      <h3>Your files, your server</h3>
      Songs you keep are tagged <code>.m4a</code> files in your own folder. <a href="https://www.navidrome.org/">Navidrome</a> can serve them to any Subsonic app. Every download can be undone. Add people and choose who may download, import or share.
    </td>
  </tr>
</table>

Bring your music with you: paste a public YouTube Music, Spotify or Apple Music playlist link, or import a full library or Spotify history export. [How to move each one](https://gettapedeck.pages.dev/import-playlists). [What's new in 0.6.2](https://github.com/toolcallsdev/tapedeck/releases/tag/v0.6.2)

Audiobooks and podcasts come from your own [Audiobookshelf](https://www.audiobookshelf.org/) server, 2.26 or newer. Connect it under **Settings › Audiobooks and podcasts**, on the iPhone under **Account › System**. Your place in a book is the same here and in Audiobookshelf's own app, and books stay out of your listening history, your recommendations and what AI agents see. Friends see them only in the Backrooms, and only if you turn that on there.

On any phone, open your server's address in Safari or Chrome and add it to your Home Screen. To listen away from home, use [Tailscale](https://tailscale.com/); the Mac app walks you through it.

**Guides:** [YouTube Music on a home server with Docker](https://gettapedeck.pages.dev/self-hosted-youtube-music) · [the desktop app, and who it isn't for](https://gettapedeck.pages.dev/youtube-music-desktop-app) · [YouTube Music into Navidrome](https://gettapedeck.pages.dev/youtube-music-to-navidrome) · [Tapedeck as a Spotify alternative](https://gettapedeck.pages.dev/self-hosted-spotify-alternative) · [listening together](https://gettapedeck.pages.dev/listen-together) · [Audiobookshelf beside your music](https://gettapedeck.pages.dev/audiobookshelf-with-music)

## Get Tapedeck

<a id="mac-app"></a>

Each desktop app brings its own server and offers updates itself, so you install one app and start listening.

| Platform | Download | Needs |
|---|---|---|
| **Mac** | [**.dmg**](https://gettapedeck.pages.dev/download/mac) | macOS 13+, Apple silicon or Intel |
| **Windows** *(preview)* | [**Installer**](https://gettapedeck.pages.dev/download/windows) · [.zip](https://gettapedeck.pages.dev/download/windows-zip) | 64-bit Windows 10 or 11 |
| **Linux** *(preview)* | [**.tar.gz**](https://gettapedeck.pages.dev/download/linux) | 64-bit x86, systemd |
| **Chromebook** *(preview)* | [**Guide**](https://gettapedeck.pages.dev/#chromebook) | ChromeOS with Linux turned on |
| **Home server** | [**Docker**](#docker) · [Python](#quick-start) | x86-64 or ARM64 |
| **iPhone** *(early)* | [**Build it**](ios/README.md) | iOS 17+, a Mac with Xcode |

> [!IMPORTANT]
> The app is not signed by Apple or Microsoft yet. macOS blocks the first launch until you click **Open Anyway**. Windows warns you first, and with Smart App Control on it does not run the app at all.

<details>
<summary><strong>First launch, step by step (Mac, Windows, Chromebook)</strong></summary>

<br>

- **Mac:** Open the DMG and drag Tapedeck to Applications. The app is not signed by Apple yet, so macOS blocks the first launch. Open **System Settings > Privacy & Security** and click **Open Anyway**. First launch creates your login and walks through a short tour.
- **Windows:** Run the installer, or unpack the portable zip and open `tapedeck-player.exe`. If Windows says it protected your PC, click **More info**, then **Run anyway**. With Smart App Control on (Windows 11) there is no such option, and Tapedeck cannot run yet.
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
> YouTube refuses audio on some data-center and VPN networks. A home connection usually works. To test yours after installing, run `tapedeck check-stream` (Docker: `docker exec tapedeck tapedeck check-stream`).

### Docker

```sh
docker run -d --name tapedeck --restart unless-stopped -p 4540:4540 \
  -v tapedeck-data:/data -v /path/to/your/music:/music \
  ghcr.io/toolcallsdev/tapedeck:0.6.2
```

The container runs as uid `1000`, so make `/path/to/your/music` writable by that user. Use the folder Navidrome reads: Tapedeck saves songs there as `Artist/Album/NN Title.m4a`, never overwrites a file, and lists only the songs it saved itself. On first start, it generates random owner and agent tokens inside `/data` and prints a one-time setup code in the logs:

```sh
docker logs tapedeck
# First-run setup code: XXXX-XXXX-XXXX
```

Open `http://<your-server>:4540` from a browser on your LAN or tailnet to create the owner login with that code. Setup closes once an owner login exists. Keep the server on your LAN or a VPN such as Tailscale; do not open the port to the internet.

Navidrome finds new songs on its next scan. To start one after each download, enter a Navidrome admin login under **Manage server › Settings**. To update, run `docker stop tapedeck && docker rm tapedeck` and the command above with the newest version: your data stays in the `tapedeck-data` volume.

To print the agent token for MCP:

```sh
docker exec tapedeck tapedeck token --show agent
```

<a id="quick-start"></a>

<details>
<summary><strong>Without Docker: the Python command line</strong></summary>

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
| Spotify, Apple Music | Reading playlist links you paste, and Spotify search. No audio | No |
| Spotify's public pages, SoundCloud | Finding related songs, by a song's title and artist | No |
| [LRCLIB](https://lrclib.net/) | Lyrics, by the song's title and artist | No |
| GitHub | Looking for new versions | No |
| [Navidrome](https://www.navidrome.org/) | Optional: plays the files you save in other apps | Your own server |
| [Audiobookshelf](https://www.audiobookshelf.org/) | Optional: your audiobooks and podcasts, and your place in them | Your own server |
| [Tailscale](https://tailscale.com/) | Optional: listening away from home | Yes |
| [The Backrooms](https://thebackrooms.app) | Optional: shows friends there what you play, carries jams and shared playlists | Yes |

No telemetry. To play music, your devices only talk to your own server.

One thing to know: so that YouTube Music's own shelves fit your taste without an account, by default Tapedeck reports **the owner's** plays to YouTube Music under one anonymous visitor ID. Songs you hide, other people's plays and plays by agents are never reported. Turn it off or get a new ID under **Settings › Recommendations**.

## What is not finished

- **Windows, Linux and Chromebook** are previews.
- **iPhone:** you build the app with Xcode and an Apple ID; it is not in the App Store. With a free Apple ID you must reinstall it every 7 days. Jams, shared playlists and Wrapped are not in it yet: use the web app.
- Spotify shows only the first 100 songs of a playlist on its public page. Liked Songs are private: copy them to a public playlist or use an account export.
- YouTube changes its player often, so install updates when they come: in the desktop app, as a new Docker image, or with `uv tool upgrade tapedeck`.

## Connect an AI agent (MCP)

Tapedeck is also an MCP server for YouTube Music. Claude and other AI agents can search the catalog, find similar songs and save music to your library. No tool starts playback. [The guide](https://gettapedeck.pages.dev/youtube-music-mcp) says what an agent can and can't see.

It serves [Model Context Protocol](https://modelcontextprotocol.io/) over Streamable HTTP at `/mcp`. Agents receive the privacy-filtered view.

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

Tapedeck reads environment variables and `~/.config/tapedeck/env` (shell environment variables take precedence). See [`deploy/tapedeck.env.example`](deploy/tapedeck.env.example).

| Variable | Default | Purpose |
|---|---|---|
| `TAPEDECK_LIBRARY` | *(required to download or run `tapedeck serve`)* | Music folder your Navidrome server reads |
| `TAPEDECK_DATA` | `~/.local/share/tapedeck` | SQLite database and caches |
| `TAPEDECK_PORT` | `4540` | Port for `tapedeck serve` |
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

Tapedeck is a personal tool for your own server. It does not host, share, or redistribute any music. This repository contains no lyrics and no music to download. Album covers and artist pictures appear only in screenshots of the app and on the desktop app's first welcome screen (see below).

- **Use it only for content you have the right to access.** The terms of YouTube and Spotify apply to how you use their content, and so does the copyright law where you live. In some countries, downloading copyrighted music without permission is illegal. You alone are responsible for how you use Tapedeck.
- **No DRM.** Tapedeck does not decrypt DRM-protected media and never fetches audio from Spotify. It reads only Spotify's public pages for track names. All audio comes from YouTube Music through [yt-dlp](https://github.com/yt-dlp/yt-dlp).
- **Trademarks.** YouTube and YouTube Music are trademarks of Google LLC. Spotify is a trademark of Spotify AB. Apple Music, iPhone, and Mac are trademarks of Apple Inc. Tapedeck is not affiliated with, endorsed by, or sponsored by Google, YouTube, Spotify, Apple, SoundCloud, LRCLIB, or Navidrome. Their names appear only to state what Tapedeck works with.
- **No warranty.** Tapedeck comes with no warranty, as sections 15 and 16 of the [license](LICENSE) state.
- **Album covers.** The desktop app's welcome screen shows 20 small album covers (`player/desktop/assets/welcome/`), because that screen appears before the server can fetch any. Each cover belongs to its artist, label, or other rights holder. They appear only to show what kind of app Tapedeck is, not to sell or stand in for the albums, and Tapedeck has no connection to those artists or labels.
- **Rights holders and takedown requests.** If you think something in this repository infringes your rights, including a cover or a screenshot, [open an issue](https://github.com/toolcallsdev/tapedeck/issues) naming the file. It will be removed from the repository and from the next release.

## License

[GPL-3.0-or-later](LICENSE). You may use, modify, and share Tapedeck. If you distribute a modified version, you must share its source under the same license.

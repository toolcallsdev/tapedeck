# Releasing the desktop apps

Tapedeck updates itself on macOS, Windows, and Linux (`player/desktop/src/update.rs`). A few seconds after it opens
(when the last check is at least an hour old), every 6 hours while it stays open, and from Tapedeck › Check for
Updates… on macOS and Windows, it reads `latest.json` from the newest GitHub release:

    https://github.com/toolcallsdev/tapedeck/releases/latest/download/latest.json

When that file names a newer version and build for this platform, the app opens its update window: "A new version
of Tapedeck is available!", the release notes (`notes` in `latest.json`, or a link to the release page), and Skip
This Version, Remind Me Later (a day) and Install Update. A skipped release doesn't open the window on its own again;
Check for Updates… still shows it. Install Update downloads the platform package (DMG on macOS, `.zip` on Windows, `.tar.gz` on Linux) and checks
its size, its SHA-256, and a minisign signature against the public key compiled into the app (`tapedeck-update.pub`).
The signature's trusted comment must read `tapedeck <version> <build>` on macOS, or
`tapedeck <version> <build> <platform>` (`windows-x86_64` / `linux-x86_64`) on Windows and Linux. On macOS the app
copies and atomically swaps `Tapedeck.app`; on Linux it unpacks and swaps the `Tapedeck` folder; on Windows it
unpacks and swaps `tapedeck-player.exe` and `resources/` in place. The old files stay as `.previous` until the new
version has run for 10 seconds, then go to the Trash / Recycle Bin.

No Apple Developer account is involved. The minisign key is the only thing that proves an update came from you.

`latest.json` itself is not signed, so the app limits what it may point at: the DMG address must be an https
`github.com/toolcallsdev/tapedeck/releases/download/…` asset (downloads may redirect only to GitHub's asset hosts),
and the page the update window opens must be under `github.com/toolcallsdev/tapedeck/releases/`. Any other download
address refuses the update; any other page address falls back to the latest release page. If the repo moves again,
change `DMG_PATH` and `NOTES_PATH` in `update.rs` in a release before the move.

## One-time setup: the release key

Do this once, before you build the first release that contains the updater. Until then
`tapedeck-update.pub` holds a placeholder: `build-dmg.sh` and `release-manifest.sh` refuse to run, and an app
built anyway (with `TAPEDECK_ALLOW_NO_UPDATE_KEY=1`) only offers the release page.

1. Install minisign: `brew install minisign` (2.0 or later).
2. Make an Ed25519 key pair. Use `-E`: minisign 2.0 makes post-quantum (SLH-DSA) keys by default, and the app's
   verifier only reads Ed25519 ones.

       mkdir -p ~/.minisign
       minisign -G -E -p player/packaging/tapedeck-update.pub -s ~/.minisign/tapedeck-update.key

   minisign asks for a password for the secret key. Keep it in your password manager.
3. Keep the secret key in one of two places:
   - **Keychain (recommended).** Store the key file base64-encoded, then move the file to the Trash and empty it:

         security add-generic-password -a "$USER" -s tapedeck-minisign -w "$(base64 < ~/.minisign/tapedeck-update.key)"

     Signing reads it with `TAPEDECK_MINISIGN_KEYCHAIN=tapedeck-minisign`. The key goes to minisign through a pipe
     and never touches the disk again.
   - **A file** outside the repo, for example `~/.minisign/tapedeck-update.key`. Signing reads it with
     `TAPEDECK_MINISIGN_KEY=~/.minisign/tapedeck-update.key`.

   Keep a second copy somewhere offline. If you lose the key, every installed copy stops trusting new updates, and
   people have to download the DMG by hand once to get an app with the new key.
4. Commit only `player/packaging/tapedeck-update.pub`. The secret key never goes in the repo.

## Each release

Every system comes out together, from one commit, or nothing comes out.

1. `player/packaging/version.py set 1.2.3` writes the version everywhere (desktop, server, web, iPhone app), and
   `player/packaging/release-notes/1.2.3.md` gets plain-text notes for the app's update window. Merge both to `main`.
2. Run the `release` workflow from `main` with that version. It runs every check, builds the Mac disk image, the Windows
   zip and installer and the Linux archive in one run with one build number, and puts them in a **draft** release that
   only the repository's owners see, with `release.json` (the commit and each file's sha256). If any system fails there
   is no draft: fix it and run it again.
3. On the Mac with the key:

       TAPEDECK_MINISIGN_KEYCHAIN=tapedeck-minisign player/packaging/publish-release.sh 1.2.3

   It downloads the draft, checks that all four packages are there, unchanged, from that commit and one build, signs
   them (`release-manifest.sh`: the disk image, the zip and the archive, each verified with `tapedeck-update.pub`),
   uploads `latest.json` and the unversioned copies `site/_redirects` links, and publishes as the last step. Anything
   that fails before that leaves the draft unpublished. Publishing makes the tag `v1.2.3`, which starts the Docker image.
4. Check it: `curl -sL https://github.com/toolcallsdev/tapedeck/releases/latest/download/latest.json` shows the new
   version with `platforms.windows-x86_64` and `platforms.linux-x86_64`. On a Mac with the previous version,
   Tapedeck › Check for Updates… shows the update window.

`latest.json`'s top-level fields are the Mac's; `platforms` serves Windows and Linux. The installer is only checked: the
updater installs the zip. `build-dmg.sh` also runs on its own, for a disk image to try.

## What keeps the systems the same

- `tests/test_versions.py`: one version in every place that has one.
- `tests/test_platform_parity.py` with `platforms.toml`: code that only some systems compile, or that does nothing on
  some, must be listed with the reason (`gap = true` when people there miss something). So must a step of the build
  workflow that skips a system, and a new `cfg` inside a function raises that file's number under `[switches]`.
- `desktop.yml`: every branch and pull request builds, tests and packages macOS, Windows and Linux with the same Rust,
  and installs the bundled server for real on each.
- `nowplaying` and `outputs` (media keys, headphones) do not compile for a system without its own module.

Releases before the updater (v0.1.0) have no `latest.json`. The app treats that 404 as "no update information yet".

## Testing the updater

`player/packaging/update-e2e.sh` runs the real app binary against a local server with a fake app, a real DMG and
throwaway keys under `player/target/` (git-ignored). It checks that a good update swaps and relaunches the app, and
that a tampered DMG, a DMG signed with another key, and an app in a folder it can't write all leave the installed
app as it was. `SHOT=1` also captures the update window to `player/target/shots/update-banner.png`. It builds the debug
binary with `TAPEDECK_TEST_UPDATE_PUBKEY`; `build-dmg.sh` refuses that variable.

## The Windows installer

`packaging/windows/Tapedeck.iss` (Inno Setup 6) installs the zip's `Tapedeck` folder for the current user only, in
`%LOCALAPPDATA%\Programs\Tapedeck`, with no admin rights. It adds a Start menu shortcut, an optional desktop
shortcut, a "Launch Tapedeck" box at the end, and an entry in Apps & Features. Uninstalling runs
`tapedeck-player.exe --remove-server --quiet` (the Scheduled Task and `%LOCALAPPDATA%\Tapedeck` go to the Recycle Bin)
and keeps the music folder, the library database and the sign-in tokens. The folder layout is the zip's, so the app
updates itself there the same way. The installer is not code-signed (there is no certificate), so Windows
SmartScreen shows "Windows protected your PC" for each downloaded copy; More info, then Run anyway. On Windows 11
with Smart App Control turned on, Windows blocks it with no Run anyway. The `desktop` workflow builds it,
installs it silently, launches it, uninstalls it and checks what is left (`packaging/windows/installer-check.ps1`).

# Releasing the Mac app

The Mac app updates itself (`player/desktop/src/update.rs`). Once a day, and from Tapedeck › Check for Updates…,
it reads `latest.json` from the newest GitHub release:

    https://github.com/toolcallsdev/tapedeck/releases/latest/download/latest.json

When that file names a newer version and build, the app shows "Tapedeck <version> is ready to install". Install
downloads the DMG and checks its size, its SHA-256 and a minisign signature against the public key compiled into
the app (`tapedeck-update.pub`). The signature's trusted comment must read `tapedeck <version> <build>`. The app
then copies the new `Tapedeck.app` next to itself, checks the bundle id, version and code signature, and swaps the
two with renames. The old app stays as `Tapedeck.app.previous` until the new one has run for 10 seconds, then goes
to the Trash.

No Apple Developer account is involved. The minisign key is the only thing that proves an update came from you.

`latest.json` itself is not signed, so the app limits what it may point at: the DMG address must be an https
`github.com/toolcallsdev/tapedeck/releases/download/…` asset (downloads may redirect only to GitHub's asset hosts),
and the page the banner opens must be under `github.com/toolcallsdev/tapedeck/releases/`. Any other download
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

1. Raise `version` in `player/Cargo.toml` (the app compares version, then the build id).
2. Build: `player/packaging/build-dmg.sh` writes `player/target/dmg-build/dist/Tapedeck-<version>-<build>.dmg`.
3. Sign and write the manifest:

       TAPEDECK_MINISIGN_KEYCHAIN=tapedeck-minisign \
         player/packaging/release-manifest.sh player/target/dmg-build/dist/Tapedeck-<version>-<build>.dmg

   It signs the DMG, checks the signature with `tapedeck-update.pub` (so a wrong secret key stops here), and writes
   `latest.json` and `<dmg>.minisig` next to the DMG. The manifest points at
   `https://github.com/toolcallsdev/tapedeck/releases/download/v<version>/Tapedeck-<version>-<build>.dmg`; set
   `TAPEDECK_RELEASE_URL` if you upload it under another name (it must stay under that `releases/download/` path).
4. Create the release `v<version>` and upload `Tapedeck-<version>-<build>.dmg` and `latest.json`. Both must be on
   the release marked Latest, because the app reads `releases/latest/download/latest.json`. If the README or the
   website links `Tapedeck.dmg`, upload a second copy under that name too.
5. Check it: `curl -sL https://github.com/toolcallsdev/tapedeck/releases/latest/download/latest.json` shows the
   new version. On a Mac with the previous version, Tapedeck › Check for Updates… shows the banner.

Releases before the updater (v0.1.0) have no `latest.json`. The app treats that 404 as "no update information yet".

## Testing the updater

`player/packaging/update-e2e.sh` runs the real app binary against a local server with a fake app, a real DMG and
throwaway keys under `player/target/` (git-ignored). It checks that a good update swaps and relaunches the app, and
that a tampered DMG, a DMG signed with another key, and an app in a folder it can't write all leave the installed
app as it was. `SHOT=1` also captures the banner to `player/target/shots/update-banner.png`. It builds the debug
binary with `TAPEDECK_TEST_UPDATE_PUBKEY`; `build-dmg.sh` refuses that variable.

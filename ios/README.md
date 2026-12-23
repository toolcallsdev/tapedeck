# Build TapeDeck for iPhone

This guide is for technical people who can use Terminal. You do not need to know Swift. You build the app yourself, with your own Apple ID.

For everyone else, use the web player. Open your server's address in Safari on the iPhone and sign in. Tap Share, then **Add to Home Screen**.

The app is early. Some pages from the Mac app are not in it yet.

## What you need

- A Mac with a current Xcode (26 or newer), from the Mac App Store. Xcode must also support the iOS version on your iPhone.
- An iPhone with iOS 17 or newer, and a cable. On iOS 26.1 and newer the app uses Liquid Glass; older iPhones get the same app with plain frosted bars.
- An Apple ID. Apple now calls it an Apple Account. A free one works.
- A running TapeDeck server that your iPhone can reach, version 0.5.1 or newer (the Mac app 0.5.1, or the `tapedeck` server package 0.2.1). Older servers can't do the QR sign-in. The [Mac app](../README.md#mac-app) includes a server. You can also [run your own](../README.md#run-it-as-a-server).

## What a free Apple ID allows

- The app stops opening after 7 days. Its signing profile expires 7 days after Apple issues it. You then build and install it again.
- You can install up to 3 apps per device this way.
- You can register up to 10 App IDs. Each expires after 7 days.
- You can register up to 3 devices. Each expires after 7 days.

Source: [Apple, Developer account overview](https://developer.apple.com/help/account/basics/about-your-developer-account/), under "Enable a personal team in Xcode".

## Steps

1. **Get the code.** In Terminal:

   ```sh
   git clone https://github.com/toolcallsdev/tapedeck
   cd tapedeck
   ```

2. **Add your Apple ID to Xcode.** Open Xcode, then **Settings > Apple Accounts** (**Accounts** in older versions). Click **+** and sign in.

3. **Find your Team ID.** In the same window, select your account and click **Manage Certificates**. Click **+**, then **Apple Development**. Then run this in Terminal:

   ```sh
   security find-certificate -c "Apple Development" -p | openssl x509 -noout -subject
   ```

   Your Team ID is the 10 characters after `OU=`. It is not the code in brackets after your name. ([Apple explains the `OU` field](https://developer.apple.com/documentation/technotes/tn3161-inside-code-signing-certificates).) If the output shows more than one certificate, or the wrong name, open **Keychain Access**, find **Apple Development: <your name>**, and read its **Organizational Unit**. That is the Team ID.

4. **Make your settings file.**

   ```sh
   cp ios/Tapedeck/Config/Local.example.xcconfig ios/Tapedeck/Config/Local.xcconfig
   open -e ios/Tapedeck/Config/Local.xcconfig
   ```

   Set `DEVELOPMENT_TEAM` to your Team ID. Set `TAPEDECK_ID_SUFFIX` to something only you would use, in letters and digits. Save the file. Git ignores it. Keep the same suffix, because each new one uses one of your 10 App IDs.

5. **Connect your iPhone.** Open the project with `open ios/Tapedeck.xcodeproj`. Plug in the iPhone and unlock it. If the iPhone asks to trust this computer, tap **Trust**.

6. **Turn on Developer Mode.** On the iPhone, open **Settings > Privacy & Security > Developer Mode** and turn it on. The iPhone restarts. After the restart, tap **Enable** and enter your passcode. The switch appears only after the iPhone has been connected to Xcode. ([Apple's steps](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device).)

7. **Build and run.** In the Xcode toolbar, choose the **Tapedeck** scheme and then your iPhone. Press the Run button (Command-R). If Xcode offers to download iOS support, accept. If your Mac asks to use a signing key, enter your Mac password and click **Always Allow**. Do not pick a team under Signing & Capabilities. That changes the project file, and your next `git pull` can fail.

8. **Trust your developer profile.** The first time, the iPhone may say "Untrusted Developer". Open **Settings > General > VPN & Device Management**. Tap your Apple ID under **Developer App**, then tap **Trust**. The iPhone needs an internet connection for this. Then press Run again.

9. **Sign in.** Scan a code from the Mac app, or type your details.
   - **Scan a code.** In the Mac app, open **Settings** and click **Show a code** next to **Add your phone**. In the iPhone app, tap **Scan a code** and allow the camera. Each code works once and expires after a few minutes. Scan it from inside the app: the iPhone's Camera app can't sign you in.
   - **Type your details.** Enter the server address, your username and your password. With the Mac app, open **Profile > Replay welcome tour** and go to **Listen on your phone** to see the Mac's address. (That page's QR code opens the web player, not this app.) With your own server, the address is `http://<server IP>:4540`.
   - At home, put the iPhone on the same Wi-Fi. If it asks to find devices on your local network, tap **Allow**.
   - Away from home, use your Tailscale address or an https address.

## Backrooms (optional)

To share what you play with Backrooms, open **Profile** in the app and find **Backrooms**. In Backrooms, open **Settings > Privacy > Connected Apps** and get a pairing code. Type it into **Pairing code** and tap **Connect**. A pairing link from Backrooms does not work on the iPhone: the app refuses those links on purpose, because another app could catch the code. Type the code instead. Only the owner of the server can connect Backrooms, so nobody else sees it on their Profile.

## Later

- **Update:** run `git pull`, then press Run again.
- **The app stopped opening:** the 7 days are over. Plug in the iPhone and press Run.
- **Xcode says the bundle identifier is not available:** change your suffix.
- **Xcode shows a signing error about the team:** check the Team ID in `Local.xcconfig`.

## CarPlay

CarPlay is off by default. A CarPlay app needs an entitlement that [Apple has to approve](https://developer.apple.com/documentation/carplay/requesting-carplay-entitlements). See [docs/CARPLAY.md](docs/CARPLAY.md).

# CarPlay

The iPhone app has a CarPlay screen, but builds leave it out unless you switch it on. CarPlay needs an entitlement that Apple grants to a paid developer team on request. A build signed with a free Apple ID can't carry it, so the default build has no CarPlay code, no CarPlay scene and no CarPlay entitlement.

## What you need

- A paid Apple Developer Program membership. A free Apple ID can't hold CarPlay entitlements.
- The CarPlay audio entitlement (`com.apple.developer.carplay-audio`) granted to your team by Apple.
- An App ID for your bundle ID (`com.tapedeck.player.<your TAPEDECK_ID_SUFFIX>`) with the CarPlay audio capability turned on.
- A provisioning profile for that App ID, chosen by hand in your build. Apple's docs say iOS won't install the app in CarPlay with automatic signing.
- An iPhone, and a car with CarPlay or Apple's CarPlay Simulator on a Mac with that iPhone connected.

## Request the entitlement

Apple's steps, from [Preparing your iOS app for CarPlay development](https://developer.apple.com/documentation/carplay/preparing-your-ios-app-for-carplay-development):

1. Go to [developer.apple.com/carplay](https://developer.apple.com/carplay) and sign in with your team's account.
2. Give your organization's details, pick the **Audio** app type and accept the terms.
3. Wait for Apple's review. If Apple approves, the entitlement shows up as a capability in your developer account.
4. In Certificates, Identifiers & Profiles, open your App ID, turn on the CarPlay audio capability and save.
5. Under Profiles, make a development profile for that App ID and your iPhone, and download it (or let Xcode download it in step 3 below).

## Switch it on

1. If you haven't yet, copy `ios/Tapedeck/Config/Local.example.xcconfig` to `Local.xcconfig` and fill in your team ID and suffix.
2. In `Local.xcconfig`, remove the `//` from the two CarPlay lines and put your profile's name in the second:

   ```
   TAPEDECK_CARPLAY = YES
   TAPEDECK_CARPLAY_PROFILE = Tapedeck CarPlay
   ```

3. Build and run on your iPhone. With the switch on, the build compiles `Tapedeck/Sources/CarPlay`, adds the CarPlay scene to Info.plist, signs with `Tapedeck/Config/CarPlay.entitlements` and your profile instead of automatic signing. `project.yml` holds the wiring.
4. Connect the iPhone to your car, or open CarPlay Simulator ([Testing your app in CarPlay Simulator](https://developer.apple.com/documentation/carplay/testing-your-app-in-carplay-simulator)). Tapedeck appears on the CarPlay home screen.

To switch it off, put the `//` back or delete the two lines.

## What the car shows

- **Discover**: your Discover shelves, songs only. Tap a song to play its shelf from there, as on the phone.
- **Queue**: the song playing now and the songs after it. Tap one to jump to it.
- **Now Playing**: the system screen, with the title, artists, cover, play/pause, next and previous the app already sends to the lock screen. Its **Up next** button opens the queue.

The phone app has no Recent, Playlists or Downloads pages yet, so the car has none either. Search, Siri requests and album or artist pages aren't built.

If you aren't signed in on the phone, Discover asks you to sign in there.

## Without the entitlement

Apple's docs say iOS doesn't show an app in CarPlay unless it has a CarPlay entitlement, so the default build has no Tapedeck icon on the car screen. The docs don't say whether the car's own Now Playing screen shows Tapedeck's controls while it plays through CarPlay without the entitlement. Nobody has tested that yet.

## Tested so far

CI builds the app twice on every push: once as shipped, checking it has no CarPlay scene, code or entitlement, and once with `TAPEDECK_CARPLAY=YES`, checking the scene, the code and the entitlement are in (`ios/scripts/carplay-check.sh`). Nobody has run the CarPlay screen in a car or in CarPlay Simulator yet: that needs a team with the entitlement.

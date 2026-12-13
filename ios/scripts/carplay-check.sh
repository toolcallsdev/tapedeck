#!/bin/bash
# Checks a built Tapedeck.app against the CarPlay switch (docs/CARPLAY.md). Run from CI after each build.
#   carplay-check.sh off <Tapedeck.app>   no CarPlay scene, no CarPlay code, no entitlement, automatic signing:
#                                         the build a free Apple ID can sign.
#   carplay-check.sh on  <Tapedeck.app>   the scene manifest names the scene delegate, the CarPlay code is in,
#                                         and the build asks for the CarPlay audio entitlement with a profile chosen by hand.
set -euo pipefail
mode=$1
app=$2
cd "$(dirname "$0")/.."   # ios/
fail() { echo "error: CarPlay $mode: $*" >&2; exit 1; }
[ -d "$app" ] || fail "no app at $app"

plist="$app/Info.plist"
get() { /usr/libexec/PlistBuddy -c "Print $1" "$plist" 2>/dev/null || true; }
role=:UIApplicationSceneManifest:UISceneConfigurations:CPTemplateApplicationSceneSessionRoleApplication

# A Debug build keeps the app's code in Tapedeck.debug.dylib, so every Mach-O at the top of the bundle is read.
# Outputs are captured before matching: `cmd | grep -q` under pipefail can fail on a match.
links=no
defines=no
while IFS= read -r bin; do
    deps=$(otool -L "$bin")
    syms=$(nm -U "$bin" 2>/dev/null || true)
    if [[ $deps == *"/CarPlay.framework/"* ]]; then links=yes; fi
    if [[ $syms == *CarPlaySceneDelegate* ]]; then defines=yes; fi
done < <(find "$app" -maxdepth 1 -type f \( -name Tapedeck -o -name '*.dylib' \))

switch=NO
if [ "$mode" = on ]; then switch=YES; fi
settings=$(xcodebuild -project Tapedeck.xcodeproj -target Tapedeck -configuration Debug -showBuildSettings TAPEDECK_CARPLAY=$switch 2>/dev/null)
setting() { awk -v k="$1" '$1 == k && $2 == "=" { sub(/^[^=]*= ?/, ""); print; exit }' <<<"$settings"; }
entitlements=$(setting CODE_SIGN_ENTITLEMENTS)
style=$(setting CODE_SIGN_STYLE)

case $mode in
off)
    [ -z "$(get "$role")" ] || fail "Info.plist declares a CarPlay scene"
    [ -z "$(get :UIApplicationSceneManifest)" ] || fail "Info.plist has a scene manifest"
    [ $links = no ] || fail "the app links CarPlay.framework"
    [ $defines = no ] || fail "the app contains CarPlaySceneDelegate"
    [ -z "$entitlements" ] || fail "CODE_SIGN_ENTITLEMENTS is '$entitlements'"
    [ "$style" = Automatic ] || fail "CODE_SIGN_STYLE is '$style'"
    ;;
on)
    [ "$(get "$role:0:UISceneClassName")" = CPTemplateApplicationScene ] || fail "no CarPlay scene in Info.plist"
    [ "$(get "$role:0:UISceneDelegateClassName")" = Tapedeck.CarPlaySceneDelegate ] || fail "the scene names the wrong delegate"
    [ "$(get :UIApplicationSceneManifest:UIApplicationSupportsMultipleScenes)" = true ] || fail "multiple scenes not declared"
    [ "$(get :UIBackgroundModes:0)" = audio ] || fail "background audio lost from Info.plist"
    [ $links = yes ] || fail "the app doesn't link CarPlay.framework"
    [ $defines = yes ] || fail "the app has no CarPlaySceneDelegate"
    [ "$entitlements" = Tapedeck/Config/CarPlay.entitlements ] || fail "CODE_SIGN_ENTITLEMENTS is '$entitlements'"
    [ "$(/usr/libexec/PlistBuddy -c 'Print :com.apple.developer.carplay-audio' "$entitlements")" = true ] \
        || fail "$entitlements doesn't grant com.apple.developer.carplay-audio"
    [ "$style" = Manual ] || fail "CODE_SIGN_STYLE is '$style'"
    ;;
*) fail "usage: carplay-check.sh off|on <Tapedeck.app>" ;;
esac
echo "CarPlay $mode: ok ($app)"

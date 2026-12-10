#!/bin/sh
# Packages a built rcad for macOS, from the repository root after `cargo build --release`:
#
#     packaging/macos/package.sh target/release/rcad macos-arm64
#
# (CADRUST_WHEELS=<folder> adds the cadrust Python wheel maturin wrote there: see below)
#
# makes rcad-macos-arm64.dmg (rCAD.app, to drag to Applications) and rcad-macos-arm64.tar.xz (the
# program alone with the docs and examples, for the command line and AI agents).
#
# Signing: MACOS_SIGN_IDENTITY is a "Developer ID Application: …" identity in your keychain (its name
# or SHA-1). Without one everything is signed ad hoc: it runs on the Mac that built it, but
# Gatekeeper refuses it once it has been downloaded with a browser.
# Notarization (needs the identity): APPLE_API_KEY_PATH (an App Store Connect API key, .p8),
# APPLE_API_KEY_ID and APPLE_API_ISSUER_ID.
set -eu
usage="usage: packaging/macos/package.sh path/to/rcad name"
bin=${1:?$usage}
name=${2:?$usage}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
bundle_id=$(plutil -extract CFBundleIdentifier raw "$here/Info.plist")
identity=${MACOS_SIGN_IDENTITY:-}
notarize=
if [ -n "$identity" ] && [ -n "${APPLE_API_KEY_PATH:-}" ] && [ -n "${APPLE_API_KEY_ID:-}" ] && [ -n "${APPLE_API_ISSUER_ID:-}" ]; then
    notarize=1
fi
dmg="$PWD/rcad-$name.dmg"
tarball="$PWD/rcad-$name.tar.xz"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# code: hardened runtime (notarization needs it) and a secure timestamp when signed for real
sign_code() {
    if [ -n "$identity" ]; then
        codesign --force --timestamp --options runtime --entitlements "$here/entitlements.plist" --sign "$identity" "$@"
    else
        codesign --force --options runtime --entitlements "$here/entitlements.plist" --sign - "$@"
    fi
}

# Wait for Apple's notary service to accept a .zip or .dmg; print its log if it doesn't.
notarize() {
    out=$(xcrun notarytool submit "$1" --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID" --wait --timeout 1h --output-format json) || true
    echo "$out"
    case $out in
    *'"status":"Accepted"'*) ;;
    *)
        id=$(echo "$out" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
        [ -n "$id" ] && xcrun notarytool log "$id" --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID" || true
        echo "notarization of $(basename "$1") failed" >&2
        exit 1
        ;;
    esac
}

cp "$bin" "$work/rcad"
xcrun strip "$work/rcad"

# rCAD.app
app="$work/dmg/rCAD.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$work/rcad" "$app/Contents/MacOS/rcad"
sed "s/@VERSION@/$version/g" "$here/Info.plist" >"$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
printf 'APPL????' >"$app/Contents/PkgInfo"
icons="$work/rcad.iconset"
mkdir "$icons"
for s in 16 32 128 256 512; do
    cp "$root/assets/icon/rcad-$s.png" "$icons/icon_${s}x${s}.png"
    if [ $s -lt 512 ]; then
        cp "$root/assets/icon/rcad-$((s * 2)).png" "$icons/icon_${s}x${s}@2x.png"
    fi
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/rcad.icns"
# cadrust, the Python bindings: CADRUST_WHEELS is the folder maturin wrote the wheel to. The wheel goes in the
# app's Resources/python and beside the program in the archive. With a Developer ID its library is signed for
# real first (unpacked, signed, packed again, so the wheel's RECORD matches); otherwise the linker's ad hoc
# signature stays
wheel=
if [ -n "${CADRUST_WHEELS:-}" ]; then
    wheel=$(ls "$CADRUST_WHEELS"/cadrust-*.whl | head -n 1)
    if [ -n "$identity" ]; then
        python3 -m wheel unpack -d "$work/wheel" "$wheel"
        find "$work/wheel" -name '*.so' | while read -r lib; do
            codesign --force --timestamp --options runtime --sign "$identity" "$lib"
        done
        mkdir "$work/wheel-signed"
        python3 -m wheel pack -d "$work/wheel-signed" "$work/wheel"/cadrust-*
        wheel=$(ls "$work/wheel-signed"/cadrust-*.whl)
    fi
    mkdir -p "$app/Contents/Resources/python"
    cp "$wheel" "$app/Contents/Resources/python/"
fi
sign_code "$app"
codesign --verify --strict --verbose=2 "$app"

# the program alone, for the archive
mkdir -p "$work/tar/rcad"
cp "$work/rcad" "$work/tar/rcad/rcad"
sign_code --identifier "$bundle_id" "$work/tar/rcad/rcad"
codesign --verify --strict --verbose=2 "$work/tar/rcad/rcad"

if [ -n "$notarize" ]; then
    # the app and the bare program in one submission; the app gets its ticket stapled, the bare
    # program (which can't hold one) is checked online by Gatekeeper
    mkdir "$work/notarize"
    ditto "$app" "$work/notarize/rCAD.app"
    cp "$work/tar/rcad/rcad" "$work/notarize/rcad"
    ditto -c -k --keepParent "$work/notarize" "$work/notarize.zip"
    notarize "$work/notarize.zip"
    xcrun stapler staple "$app"
fi

# the disk image: rCAD.app and a link to Applications to drag it to, and unless it's notarized, how
# to open it the first time
ln -s /Applications "$work/dmg/Applications"
if [ -z "$notarize" ]; then
    cp "$here/first-open.txt" "$work/dmg/If rCAD won't open.txt"
fi
rm -f "$dmg"
# (hdiutil sometimes fails with "Resource busy" on CI machines: try again)
for try in 1 2 3 4 5; do
    hdiutil create -volname "rCAD $version" -srcfolder "$work/dmg" -fs HFS+ -format UDZO -ov "$dmg" && break
    [ $try -lt 5 ] || exit 1
    sleep $((try * 5))
done
if [ -n "$identity" ]; then
    codesign --force --timestamp --sign "$identity" "$dmg"
fi
if [ -n "$notarize" ]; then
    notarize "$dmg"
    xcrun stapler staple "$dmg"
    spctl --assess --type execute --verbose=2 "$app"
    spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
fi

cp "$root/LICENSE" "$root/README.md" "$root/AGENTS.md" "$root/SCRIPTING.md" "$root/.mcp.json" "$work/tar/rcad/"
cp -R "$root/examples" "$work/tar/rcad/"
if [ -n "$wheel" ]; then
    mkdir "$work/tar/rcad/python"
    cp "$wheel" "$work/tar/rcad/python/"
fi
mkdir "$work/tar/rcad/icon"
cp "$root/assets/icon/rcad.svg" "$root"/assets/icon/rcad-*.png "$work/tar/rcad/icon/"
rm -f "$tarball"
tar -C "$work/tar" -cJf "$tarball" rcad

if [ -n "$notarize" ]; then
    echo "rCAD $version: signed and notarized"
elif [ -n "$identity" ]; then
    echo "rCAD $version: signed, not notarized (set APPLE_API_KEY_PATH, APPLE_API_KEY_ID and APPLE_API_ISSUER_ID)"
else
    echo "rCAD $version: signed ad hoc (set MACOS_SIGN_IDENTITY to sign it with a Developer ID)"
fi
ls -l "$dmg" "$tarball"

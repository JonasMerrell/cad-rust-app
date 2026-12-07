# macOS packaging

`package.sh` turns a built `rcad` into the two macOS release files:

- `rcad-macos-arm64.dmg`: `rCAD.app` and a link to Applications to drag it to.
- `rcad-macos-arm64.tar.xz`: the program alone with the docs, examples and `.mcp.json`, for the
  command line and AI agents.

```sh
cargo build --release
packaging/macos/package.sh target/release/rcad macos-arm64
```

Both use the same program, signed ad hoc with the hardened runtime. Because it isn't signed with a
Developer ID and notarized, macOS blocks it the first time after it is downloaded with a browser, and
the user allows it once in System Settings → Privacy & Security → Open Anyway. The DMG holds
`If rCAD won't open.txt` (`first-open.txt`) with those steps, and the README's Install section has them
too.

## Optional: signing and notarization

With an Apple Developer Program membership the build can be signed and notarized instead, so it opens
with no warning; the DMG then leaves out the note.

`.github/workflows/release.yml` signs and notarizes the macOS build when these repository secrets
are set (Settings → Secrets and variables → Actions). Without them it signs ad hoc.

| secret | what |
|---|---|
| `MACOS_CERTIFICATE_P12` | the Developer ID Application certificate and its private key, exported as .p12, base64 (`base64 -i rcad.p12 \| pbcopy`) |
| `MACOS_CERTIFICATE_PASSWORD` | the password the .p12 was exported with |
| `APPLE_API_KEY_P8` | an App Store Connect API key, the whole text of its `AuthKey_XXXXXXXXXX.p8` |
| `APPLE_API_KEY_ID` | that key's ID (the `XXXXXXXXXX`) |
| `APPLE_API_ISSUER_ID` | the issuer ID shown above the keys list |

To get them (needs the Apple Developer Program):

1. **Certificate.** In Xcode → Settings → Accounts → Manage Certificates, add a *Developer ID
   Application* certificate (or create one at developer.apple.com → Certificates). Then in Keychain
   Access, under My Certificates, right-click *Developer ID Application: …* → Export, as .p12 with a
   password.
2. **API key.** At appstoreconnect.apple.com → Users and Access → Integrations → App Store Connect
   API → Team Keys, generate a key with the *Developer* role. Download the .p8 (it can only be
   downloaded once) and note its key ID and the issuer ID.

To sign and notarize on your own Mac instead, with the certificate in your login keychain:

```sh
export MACOS_SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
export APPLE_API_KEY_PATH=~/keys/AuthKey_XXXXXXXXXX.p8 APPLE_API_KEY_ID=XXXXXXXXXX APPLE_API_ISSUER_ID=…
packaging/macos/package.sh target/release/rcad macos-arm64
```

Check a result the way Gatekeeper will:

```sh
spctl --assess --type execute -vv /Applications/rCAD.app      # accepted, source=Notarized Developer ID
spctl --assess --type open --context context:primary-signature -vv rcad-macos-arm64.dmg
```

## The app

`Info.plist` gives the bundle ID (`io.github.jonasmerrell.rcad`), version (filled in from
`Cargo.toml`), icon (made from `assets/icon` with `iconutil`) and the reason shown when macOS asks
for local network access (printers, CNC machines, `rcad serve`). `entitlements.plist` is the
hardened runtime with no exceptions. Started from the Finder, rCAD adds the Homebrew and
`~/.local/bin` folders to its `PATH`, so it finds `git`, `gh`, `claude` and slicers (`main.rs`).

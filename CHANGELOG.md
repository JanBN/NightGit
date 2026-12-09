# Changelog

Versions follow [Semantic Versioning](https://semver.org): `MAJOR.MINOR.PATCH`.
Write changes under **Unreleased** as you go. On release, rename that heading to the version and date.

## Unreleased

- macOS support (Apple Silicon and Intel): settings in `~/Library/Application Support/NightGit`, tokens in the macOS Keychain, `Cmd` shortcuts.
- macOS app bundle and DMG, built with `scripts/macos/build.sh`; releases with `scripts/macos/release.sh`. The app is ad-hoc signed, not notarized.
- GitHub Actions workflow that tests and builds the macOS app.

## 0.1.0

First public release of NightGit.

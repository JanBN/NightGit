#!/usr/bin/env bash
# Builds dist/NightGit.app and dist/NightGit-<version>-macos-<arch>.dmg
# Usage: scripts/macos/build.sh [--universal | --native] [--no-dmg]
#   --universal  Apple Silicon + Intel in one app (default)
#   --native     only this Mac's processor, about twice as fast
set -euo pipefail

# shellcheck source=scripts/macos/common.sh
. "$(cd "$(dirname "$0")" && pwd)/common.sh"

UNIVERSAL=1
DMG=1
for arg in "$@"; do
    case "$arg" in
        --universal) UNIVERSAL=1 ;;
        --native) UNIVERSAL=0 ;;
        --no-dmg) DMG=0 ;;
        *) die "Unknown argument '$arg'. Use --universal, --native or --no-dmg." ;;
    esac
done

require_macos
setup_env
check_prerequisites
cd "$ROOT"

VERSION="$(cargo_version Cargo.toml)"
[ -n "$VERSION" ] || die "No version found in Cargo.toml."
ICON_SOURCE="$ROOT/assets/icon-macos.png"
[ -f "$ICON_SOURCE" ] || die "Missing $ICON_SOURCE"

DIST="$ROOT/dist"
APP="$DIST/$APP_NAME.app"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/nightgit-build.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM

say "Building $APP_NAME $VERSION (release)"
if [ "$UNIVERSAL" = 1 ]; then
    command -v rustup >/dev/null 2>&1 ||
        die "A universal build needs rustup (https://rustup.rs). Or use: build.sh --native"
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --target aarch64-apple-darwin
    cargo build --release --target x86_64-apple-darwin
    BINARY="$WORK/$BIN_NAME"
    lipo -create -output "$BINARY" \
        "$CARGO_TARGET_DIR/aarch64-apple-darwin/release/$BIN_NAME" \
        "$CARGO_TARGET_DIR/x86_64-apple-darwin/release/$BIN_NAME"
    ARCH="universal"
else
    cargo build --release
    BINARY="$CARGO_TARGET_DIR/release/$BIN_NAME"
    ARCH="$(lipo -archs "$BINARY" | tr ' ' '-')"
fi

say "Assembling $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/$BIN_NAME"
chmod 755 "$APP/Contents/MacOS/$BIN_NAME"
printf 'APPL????' >"$APP/Contents/PkgInfo"

ICONSET="$WORK/$APP_NAME.iconset"
mkdir "$ICONSET"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$ICON_SOURCE" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$ICON_SOURCE" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/$APP_NAME.icns"

cat >"$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>$APP_NAME</string>
    <key>CFBundleDisplayName</key>
    <string>$APP_NAME</string>
    <key>CFBundleIdentifier</key>
    <string>$BUNDLE_ID</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>$BIN_NAME</string>
    <key>CFBundleIconFile</key>
    <string>$APP_NAME</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>LSMinimumSystemVersion</key>
    <string>$MIN_MACOS</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
    <key>NSAppleEventsUsageDescription</key>
    <string>NightGit uses this to open a repository in other apps, such as Terminal.</string>
    <key>NSHumanReadableCopyright</key>
    <string>MIT License</string>
</dict>
</plist>
EOF
plutil -lint "$APP/Contents/Info.plist" >/dev/null

say "Signing (ad-hoc)"
xattr -cr "$APP"
codesign --force --sign - "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"
say "App ready: $APP ($(lipo -archs "$APP/Contents/MacOS/$BIN_NAME"))"

if [ "$DMG" = 1 ]; then
    DMG_PATH="$DIST/$APP_NAME-$VERSION-macos-$ARCH.dmg"
    say "Creating $DMG_PATH"
    STAGE="$WORK/dmg"
    mkdir "$STAGE"
    ditto "$APP" "$STAGE/$APP_NAME.app"
    ln -s /Applications "$STAGE/Applications"
    rm -f "$DMG_PATH"
    # hdiutil now and then fails with "Resource busy", mostly on CI machines.
    attempt=1
    until hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE" -ov -format UDZO "$DMG_PATH"; do
        [ "$attempt" -lt 3 ] || die "hdiutil could not create the DMG."
        attempt=$((attempt + 1))
        sleep 5
    done
    hdiutil verify "$DMG_PATH" >/dev/null
    say "DMG ready: $DMG_PATH"
fi

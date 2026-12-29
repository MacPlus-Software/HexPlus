#!/bin/sh
set -eu

# Build Universal (arm64 + x86_64) Hex Plus.app for macOS.
# Produces:
#   target/app/Hex Plus.app
# Optional:
#   HEX_TEAM_ID=ZCQ7H77CA9        sign with Developer ID Application
#   HEX_RELEASE_UNSIGNED=1        sign ad-hoc (for signing on another Mac)

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
. "$root/scripts/macos-signing.sh"

if [ "${HEX_RELEASE_UNSIGNED:-}" = 1 ]; then
  team_id=
  identity=-
  app_name="Hex Plus"
  bundle_id=com.macplus-software.hexplus
else
  team_id=${HEX_TEAM_ID:?Set HEX_TEAM_ID or HEX_RELEASE_UNSIGNED=1}
  identity=$(hex_codesign_identity "$team_id")
  app_name="Hex Plus"
  bundle_id=com.macplus-software.hexplus
fi

icon_output="$root/target/AppIcon.assets"
icon_info="$root/target/AppIcon-info.plist"
version=$(hex_version "$root")
build_number=$(hex_build_number "$version")
bundle_name="$app_name.app"
executable_name=hex

bundle="$root/target/app/$bundle_name"
executable="$bundle/Contents/MacOS/$executable_name"

sign() {
  if [ "$identity" = - ]; then
    codesign --force --sign - "$@"
  else
    codesign --force --timestamp --options runtime --sign "$identity" "$@"
  fi
}

export MACOSX_DEPLOYMENT_TARGET=15.0

host_arch=$(uname -m)
if [ "$host_arch" = "x86_64" ]; then
  x64_dir="$root/target/release"
  arm64_dir="$root/target/aarch64-apple-darwin/release"
  echo "Building native x86_64..." >&2
  SCRAWL_HELPER_PLIST="$root/packaging/macos/scrawl-helper-Info.plist" \
    cargo build --locked --release --manifest-path "$root/Cargo.toml" >&2
  echo "Cross-compiling arm64 (aarch64-apple-darwin)..." >&2
  CMAKE_OSX_ARCHITECTURES=arm64 \
    SCRAWL_HELPER_PLIST="$root/packaging/macos/scrawl-helper-Info.plist" \
    cargo build --locked --release --target aarch64-apple-darwin --manifest-path "$root/Cargo.toml" >&2
else
  arm64_dir="$root/target/release"
  x64_dir="$root/target/x86_64-apple-darwin/release"
  echo "Building native arm64..." >&2
  SCRAWL_HELPER_PLIST="$root/packaging/macos/scrawl-helper-Info.plist" \
    cargo build --locked --release --manifest-path "$root/Cargo.toml" >&2
  echo "Cross-compiling x86_64 (x86_64-apple-darwin)..." >&2
  CMAKE_OSX_ARCHITECTURES=x86_64 \
    SCRAWL_HELPER_PLIST="$root/packaging/macos/scrawl-helper-Info.plist" \
    cargo build --locked --release --target x86_64-apple-darwin --manifest-path "$root/Cargo.toml" >&2
fi

rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$bundle/Contents/Library"

lipo -create "$x64_dir/hex" "$arm64_dir/hex" -output "$executable"
lipo -create "$x64_dir/scrawl-helper" "$arm64_dir/scrawl-helper" -output "$bundle/Contents/MacOS/scrawl-helper"
chmod +x "$executable" "$bundle/Contents/MacOS/scrawl-helper"

cp "$root/app/Info.plist" "$bundle/Contents/Info.plist"
cp "$root/LICENSE" "$root/LICENSE-EXCEPTION.md" "$root/LICENSE-HEX-MIT" "$root/THIRD_PARTY_NOTICES.md" "$bundle/Contents/Resources/"

HEX_VERSION="$version" HEX_BUILD_NUMBER="$build_number" HEX_TEAM_ID="$team_id" HEX_CODESIGN_IDENTITY="${identity#-}" HEX_SKIP_INSTALL_SCRIPT=1 \
  "$root/scripts/build-hex-microphone-driver.sh" "$bundle/Contents/Library" >&2

/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $version" "$bundle/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $build_number" "$bundle/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier $bundle_id" "$bundle/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleExecutable $executable_name" "$bundle/Contents/Info.plist"
plutil -replace CFBundleName -string "$app_name" "$bundle/Contents/Info.plist"
plutil -replace CFBundleDisplayName -string "$app_name" "$bundle/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleURLTypes:0:CFBundleURLName $bundle_id" "$bundle/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleURLTypes:0:CFBundleURLSchemes:0 hexplus" "$bundle/Contents/Info.plist"
plutil -replace NSCameraUsageDescription -string "Hex Plus uses your camera when you add it to a screen recording. Camera access also lets Hex Plus mirror and record a connected iPhone's screen." "$bundle/Contents/Info.plist"

rm -rf "$icon_output"
mkdir -p "$icon_output"
xcrun actool "$root/app/AppIcon.icon" \
  --compile "$icon_output" \
  --platform macosx \
  --minimum-deployment-target 15.0 \
  --app-icon AppIcon \
  --standalone-icon-behavior all \
  --output-partial-info-plist "$icon_info" \
  --output-format human-readable-text \
  --warnings \
  --notices >&2
cp "$icon_output/AppIcon.icns" "$icon_output/Assets.car" "$bundle/Contents/Resources/"

sign "$bundle/Contents/Library/HexMicrophone.driver"
sign --identifier "$bundle_id.scrawl-helper" "$bundle/Contents/MacOS/scrawl-helper"
sign --entitlements "$root/.github/release/hex.entitlements" "$bundle"
codesign --verify --deep --strict --verbose=2 "$bundle"
lipo -info "$executable" "$bundle/Contents/MacOS/scrawl-helper" >&2
echo "$bundle"

#!/bin/sh
set -eu

# Package a signed (and notarized) "Hex Plus.app" into HexPlus.zip + HexPlus.json
# Usage:
#   ./scripts/package-release.sh "/path/to/Hex Plus.app" "/path/to/out-dir" [sequence]

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
app_path=${1:?Pass path to Hex Plus.app}
out_dir=${2:?Pass output directory}
sequence=${3:-1}

version=$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$app_path/Contents/Info.plist")
mkdir -p "$out_dir"
zip_path="$out_dir/HexPlus.zip"
manifest_path="$out_dir/HexPlus.json"

rm -f "$zip_path"
ditto -c -k --sequesterRsrc --keepParent "$app_path" "$zip_path"

size=$(stat -f%z "$zip_path")
sha256=$(shasum -a 256 "$zip_path" | awk '{print $1}')
published_at=$(date -u +"%Y-%m-%dT%H:%M:%SZ")

cat > "$manifest_path" <<EOF
{
  "schema": 1,
  "app": "hexplus",
  "artifact": "desktop",
  "channel": "stable",
  "sequence": $sequence,
  "published_at": "$published_at",
  "release": {
    "version": "$version",
    "rollout_percent": 100,
    "required": false,
    "notes_url": "https://github.com/MacPlus-Software/HexPlus/releases",
    "distributions": [
      { "kind": "direct" }
    ],
    "targets": {
      "macos-universal": {
        "url": "HexPlus.zip",
        "size": $size,
        "sha256": "$sha256"
      }
    }
  }
}
EOF

echo "Packaged:"
echo "  ZIP:      $zip_path ($size bytes, sha256=$sha256)"
echo "  Manifest: $manifest_path"

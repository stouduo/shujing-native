#!/bin/bash
# Build the two macOS prototypes side by side without touching the production app.
set -euo pipefail
cd "$(dirname "$0")"
if [[ "$(uname -s)" != Darwin ]]; then echo '需要 macOS' >&2; exit 1; fi
cargo build --release --locked --features cpui,gpui --bins
target_dir="${CARGO_TARGET_DIR:-target}"
out="$target_dir/packages/lab-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$out"
for name in CPUI GPUI; do
  engine=$(printf %s "$name" | tr '[:upper:]' '[:lower:]')
  app="$out/数镜 $name.app"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
  cp "$target_dir/release/shujing-$engine" "$app/Contents/MacOS/"
  cp ../../assets/AppIcon.icns "$app/Contents/Resources/"
  if [[ "$name" == GPUI ]]; then cp LICENSE-gpui-input "$app/Contents/Resources/"; fi
  cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>数镜 $name</string>
<key>CFBundleDisplayName</key><string>数镜 $name</string>
<key>CFBundleIdentifier</key><string>com.shujing.lab.$engine</string>
<key>CFBundleExecutable</key><string>shujing-$engine</string>
<key>CFBundleIconFile</key><string>AppIcon.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
</dict></plist>
PLIST
  plutil -lint "$app/Contents/Info.plist"
  codesign --force --sign - --timestamp=none "$app"
  codesign --verify --deep --strict "$app"
done
ditto -c -k --sequesterRsrc "$out" "$out.zip"
unzip -tq "$out.zip"
echo "$out"

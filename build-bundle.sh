#!/bin/bash
# 打包 数镜 Native.app(本机安装/分发)
set -e
cd "$(dirname "$0")"

VERSION=$(grep '^version' crates/app/Cargo.toml | sed 's/.*"\(.*\)"/\1/')
NAME="数镜"
BUNDLE="/tmp/数镜.app"

echo "==> release 构建"
# 精简口径先编(mcp/cli 都是 core 的 default-features=false 消费者):
# 一条命令同时编 app 会做 feature 并集,mcp 拿到 heavy 配置白裁(批次44 的坑)。
# plugin-duckdb 不依赖 core,单独编,产物留给发版 asset(不进 .app,按插件分发)
cargo build --release -p shujing-mcp
cargo build --release -p shujing-app
cargo build --release -p plugin-duckdb

echo "==> 组装 .app (v$VERSION)"
rm -rf "$BUNDLE"
mkdir -p "$BUNDLE/Contents/MacOS" "$BUNDLE/Contents/Resources"
cp target/release/shujing-app "$BUNDLE/Contents/MacOS/shujing-native"
# MCP Server 随包分发:.mcp.json 可直接指向 /Applications/数镜.app/Contents/MacOS/shujing-mcp
cp target/release/shujing-mcp "$BUNDLE/Contents/MacOS/shujing-mcp"
cp assets/AppIcon.icns "$BUNDLE/Contents/Resources/AppIcon.icns"
mkdir -p "$BUNDLE/Contents/Resources/Licenses/egui-wgpu"
cp vendor/egui-wgpu/LICENSE-{MIT,APACHE} "$BUNDLE/Contents/Resources/Licenses/egui-wgpu/"

cat > "$BUNDLE/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>数镜</string>
    <key>CFBundleDisplayName</key><string>数镜</string>
    <key>CFBundleIdentifier</key><string>com.shujing.desktop</string>
    <key>CFBundleExecutable</key><string>shujing-native</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

echo "==> 打包完成: $BUNDLE"
echo "    安装: cp -R '$BUNDLE' /Applications/数镜.app"

#!/usr/bin/env bash
# 打包成 RayCN.app（无 Dock 图标），可拖到「应用程序」并设为登录项
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release

APP="target/RayCN.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/raycast-cn "$APP/Contents/MacOS/RayCN"
# 听写组件（build.rs 用 swiftc 编译；没有 Xcode 命令行工具时不存在）
if [ -f target/release/raycn-dictate ]; then
  cp target/release/raycn-dictate "$APP/Contents/MacOS/raycn-dictate"
else
  echo "⚠️  没有找到 raycn-dictate，听写功能不可用（需要 xcode-select --install 后重新编译）"
fi

# 应用图标：用 assets/icon/AppIcon.png（1024×1024）生成各个尺寸的 .icns
mkdir -p "$APP/Contents/Resources"
ICON_PNG="assets/icon/AppIcon.png"
ICON_ICNS="$APP/Contents/Resources/AppIcon.icns"
if [ -f "$ICON_PNG" ] && command -v iconutil >/dev/null 2>&1; then
  ICONSET="target/AppIcon.iconset"
  rm -rf "$ICONSET"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$ICON_PNG" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sips -z "$((sz * 2))" "$((sz * 2))" "$ICON_PNG" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$ICON_ICNS"
  rm -rf "$ICONSET"
elif [ -f assets/icon/AppIcon.icns ]; then
  cp assets/icon/AppIcon.icns "$ICON_ICNS"
else
  echo "⚠️  没有找到图标 assets/icon/AppIcon.png，使用系统默认图标"
fi

cat > "$APP/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>RayCN</string>
  <key>CFBundleDisplayName</key><string>RayCN 启动器</string>
  <key>CFBundleIdentifier</key><string>com.yuanshuo.raycn</string>
  <key>CFBundleExecutable</key><string>RayCN</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>0.1.0</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>LSUIElement</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>RayCN 听写需要使用麦克风，把你说的话转成文字。</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>RayCN 听写使用 macOS 语音识别（优先本地离线识别）把语音转成文字。</string>
  <key>NSAppleEventsUsageDescription</key><string>RayCN 需要控制其他应用来执行窗口管理、粘贴和系统命令。</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
</dict>
</plist>
EOF

# 让访达重新读取图标
touch "$APP"

echo "✅ 已生成 $APP"
echo "   拷贝到应用程序：rm -rf /Applications/RayCN.app && cp -R $APP /Applications/"
echo "   图标没更新时：killall Dock Finder"
echo "   开机自启：系统设置 → 通用 → 登录项 → 添加 RayCN"

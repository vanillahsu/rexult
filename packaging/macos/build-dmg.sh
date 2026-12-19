#!/bin/bash
# 把 rexult-game 包成 rexult.app，再做成 dmg。只能在 macOS 上執行。
# 用法：packaging/macos/build-dmg.sh [--skip-build]
# 環境變數：REXULT_BIN=已編好的 rexult-game 路徑（略過 cargo build）、OUT_DIR=輸出目錄（預設 dist/）、
#           CODESIGN_IDENTITY=簽章身分（預設 "-"，即 ad-hoc；要公證請給 Developer ID）。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PKG="$ROOT/packaging"
OUT_DIR="${OUT_DIR:-$ROOT/dist}"
VERSION="$(awk -F'"' '/^\[workspace.package\]/{f=1} f&&/^version/{print $2; exit}' "$ROOT/Cargo.toml")"
ARCH="$(uname -m)"
IDENT="${CODESIGN_IDENTITY:--}"

BIN="${REXULT_BIN:-}"
if [ -z "$BIN" ]; then
  if [ "${1:-}" != "--skip-build" ]; then
    (cd "$ROOT" && cargo build --release -p rexult-game)
  fi
  BIN="${CARGO_TARGET_DIR:-$ROOT/target}/release/rexult-game"
fi
[ -x "$BIN" ] || { echo "找不到執行檔：$BIN" >&2; exit 1; }

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
APP="$WORK/rexult.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/rexult-game"
cp "$PKG/macos/launcher.sh" "$APP/Contents/MacOS/rexult-launcher"
chmod +x "$APP/Contents/MacOS/rexult-game" "$APP/Contents/MacOS/rexult-launcher"
sed "s/@VERSION@/$VERSION/g" "$PKG/macos/Info.plist.in" > "$APP/Contents/Info.plist"
cp "$ROOT/COPYING" "$APP/Contents/Resources/COPYING"

# .icns：由 1024 的 PNG 縮出各尺寸。
ICONSET="$WORK/rexult.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$PKG/icons/rexult.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$PKG/icons/rexult.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/rexult.icns"

# 保險：套件內不可有原版遊戲資料或譯文。
if find "$APP" \( -iname 'translations' -o -iname '*.zh-TW.json' -o -iname '*.flx' -o -iname '*.vga' -o -iname 'usecode' -o -iname 'u7*' -o -iname 'static' -o -iname '*.sav' \) | grep -q .; then
  echo "套件內出現不該有的檔案（遊戲資料／譯文／存檔），中止。" >&2
  exit 1
fi

codesign --force --deep --sign "$IDENT" "$APP"
codesign --verify --deep --strict "$APP"

STAGE="$WORK/dmg"
mkdir -p "$STAGE" "$OUT_DIR"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
DMG="$OUT_DIR/rexult-$VERSION-macos-$ARCH.dmg"
rm -f "$DMG"
hdiutil create -volname "rexult $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
echo "已產生：$DMG"

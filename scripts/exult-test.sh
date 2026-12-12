#!/bin/bash
# 把 rexult 產生的 usecode 補丁放進「隔離的副本」，用 Exult 載入測試。
# 不會動到原本的遊戲目錄與你的存檔：遊戲資料複製到暫存目錄，HOME 也指向暫存目錄。
#
# 用法：scripts/exult-test.sh <遊戲目錄> <補丁usecode檔> [--bg|--si] [--with-save]
#   --with-save  把你現有的存檔複製一份到暫存 HOME（唯讀複製），可直接「繼續遊戲」。
set -euo pipefail
GAME="${1:?缺少遊戲目錄}"; PATCH="${2:?缺少補丁 usecode 檔}"; shift 2
MODE=--bg; SAVE=0
for a in "$@"; do case "$a" in --bg|--si) MODE=$a;; --with-save) SAVE=1;; esac; done
KEY=blackgate; [ "$MODE" = "--si" ] && KEY=serpentisle

W="${REXULT_EXULT_TMP:-${TMPDIR:-/tmp}/rexult-exult}"
rm -rf "$W"; mkdir -p "$W/game" "$W/home/Library/Application Support/Exult"
rsync -a --exclude DOSBOX "$GAME"/ "$W/game/"
mkdir -p "$W/game/patch"; cp "$PATCH" "$W/game/patch/usecode"
cat > "$W/home/Library/Application Support/Exult/exult.cfg" <<CFG
<config><disk><game><$KEY><path>$W/game</path></$KEY></game></disk></config>
CFG
if [ "$SAVE" = 1 ]; then
  SRC="$HOME/Library/Application Support/Exult/$KEY"
  [ -d "$SRC" ] && mkdir -p "$W/home/Library/Application Support/Exult/$KEY" && cp "$SRC"/*.sav "$W/home/Library/Application Support/Exult/$KEY/" 2>/dev/null || true
fi
echo "暫存環境：$W"
HOME="$W/home" exec exult $MODE --nomenu -c "$W/home/Library/Application Support/Exult/exult.cfg"

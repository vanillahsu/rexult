#!/bin/bash
# rexult.app 的啟動器：決定原版遊戲資料夾後啟動 rexult-game。
# 套件內不含任何原版遊戲資料；資料夾由使用者指定，記在 ~/Library/Application Support/rexult/game_dir。
# 優先順序：環境變數 REXULT_GAME_DIR → 記住的資料夾 → /Library/Application Support/Exult → 跳出選取視窗。
HERE="$(cd "$(dirname "$0")" && pwd)"
CONF_DIR="$HOME/Library/Application Support/rexult"
CONF="$CONF_DIR/game_dir"

choose_dir() {
  /usr/bin/osascript <<'OSA' 2>/dev/null
POSIX path of (choose folder with prompt "請選擇 Ultima VII 原版遊戲所在的資料夾（內含 STATIC 資料夾，或 blackgate／serpentisle 子資料夾）")
OSA
}

alert() {
  /usr/bin/osascript -e 'on run argv' -e 'display alert (item 1 of argv) message (item 2 of argv) as critical' -e 'end run' "$1" "$2" >/dev/null 2>&1
}

GAME_DIR=""
if [ -n "$REXULT_GAME_DIR" ]; then
  GAME_DIR="$REXULT_GAME_DIR"
elif [ -s "$CONF" ] && [ -d "$(cat "$CONF")" ]; then
  GAME_DIR="$(cat "$CONF")"
elif [ -d "/Library/Application Support/Exult" ]; then
  GAME_DIR="/Library/Application Support/Exult"
else
  GAME_DIR="$(choose_dir)" || exit 0
  GAME_DIR="${GAME_DIR%/}"
  [ -n "$GAME_DIR" ] || exit 0
fi

"$HERE/rexult-game" "$GAME_DIR"
STATUS=$?
# 結束碼 2＝在該資料夾底下找不到遊戲：忘掉記住的資料夾，下次重新選。
if [ "$STATUS" -eq 2 ]; then
  rm -f "$CONF"
  alert "找不到 Ultima VII 遊戲資料" "「$GAME_DIR」底下找不到遊戲。下次啟動時會再請你選擇資料夾。"
  exit 2
fi
# 能進到遊戲就記住這個資料夾（只在使用者自己選的、或環境變數指定時寫入）。
if [ "$STATUS" -eq 0 ] && [ "$GAME_DIR" != "/Library/Application Support/Exult" ]; then
  mkdir -p "$CONF_DIR" && printf '%s' "$GAME_DIR" > "$CONF"
fi
exit "$STATUS"

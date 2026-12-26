#!/bin/sh
# Opens nyxr.app the way Finder does, against the fake server, types into it and
# takes pictures. Usage: mac_app.sh NYXR_APP OUT_DIR
set -eu
here=$(cd "$(dirname "$0")" && pwd)
app=$(cd "$1" && pwd) out=$(cd "$2" && pwd)
plutil -extract NSCameraUsageDescription raw -o - "$app/Contents/Info.plist" | grep -q camera
plutil -extract NSMicrophoneUsageDescription raw -o - "$app/Contents/Info.plist" | grep -q 'voice messages'
plutil -extract NSAudioCaptureUsageDescription raw -o - "$app/Contents/Info.plist" | grep -q 'other apps'
tmp=$(mktemp -d)
port=18473
python3 "$here/mock_server.py" --port $port > "$tmp/server" &
server=$!
trap 'kill $server; pkill -f "$app/Contents/MacOS/nyxr" || true; rm -rf "$tmp"' EXIT
mkdir -p "$tmp/nyxr"
printf 'instance = "http://127.0.0.1:%s"\n' $port > "$tmp/nyxr/config.toml"
printf mock-token > "$tmp/nyxr/session"
sleep 1
open -n --env XDG_CONFIG_HOME="$tmp" --env XDG_CACHE_HOME="$tmp/cache" "$app"
sleep 6
screencapture -x "$out/window.png"

press() { osascript -e "tell application \"System Events\" to $1"; }
press 'keystroke "k" using command down'
sleep 1
press 'keystroke "gen"'
sleep 1
press 'key code 36'
sleep 2
# Exercise the native menu target as well as a key equivalent.
press 'keystroke "first"'
press 'keystroke "a" using command down'
press 'keystroke "replace me"'
press 'tell process "nyxr" to click menu item "Select All" of menu "Edit" of menu bar item "Edit" of menu bar 1'
press 'keystroke "two words gone"'
# Option+Backspace takes a word, Cmd+Left goes to the start of the line.
press 'key code 51 using option down'
press 'key code 123 using command down'
press 'keystroke "only "'
sleep 1
screencapture -x "$out/typed.png"
press 'key code 36'
sleep 2
curl -sf "http://127.0.0.1:$port/log" > "$tmp/log"
pgrep -f "$app/Contents/MacOS/nyxr" > /dev/null || { echo "The app ended" >&2; exit 1; }
grep -o '"content": "only two words *"' "$tmp/log" || { echo "The keys did not arrive" >&2; tail -c 1500 "$tmp/log" >&2; exit 1; }

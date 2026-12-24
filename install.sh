#!/bin/sh
# Installs nyxr for the current user, or under PREFIX when it is set.
set -eu
cd "$(dirname "$0")"
prefix=${PREFIX:-$HOME/.local}
bin=target/release/nyxr icon=assets/nyxr.svg
# In a release download everything sits next to this script.
[ -f nyxr ] && bin=nyxr icon=nyxr.svg
[ -f "$bin" ] || { echo "Build it first: cargo build --release" >&2; exit 1; }
install -Dm755 "$bin" "$prefix/bin/nyxr"
install -Dm644 nyxr.desktop "$prefix/share/applications/nyxr.desktop"
install -Dm644 "$icon" "$prefix/share/icons/hicolor/scalable/apps/nyxr.svg"
echo "Installed to $prefix"

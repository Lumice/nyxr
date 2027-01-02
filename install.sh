#!/bin/sh
# Installs nyxr for the current user. PREFIX is another place for it on Linux, and
# APP_DIR another folder for nyxr.app on a Mac.
set -eu
prefix=${PREFIX:-$HOME/.local}
# A relative one counts from where you are, not from here.
case $prefix in /*) ;; *) prefix=$PWD/$prefix ;; esac
out=${APP_DIR:-$HOME/Applications}
case $out in /*) ;; *) out=$PWD/$out ;; esac
cd "$(dirname "$0")"
bin=target/release/nyxr icon=assets/nyxr.svg
# In a release download everything sits next to this script.
[ -f nyxr ] && bin=nyxr icon=nyxr.svg
[ -f "$bin" ] || { echo "Build it first: cargo build --release" >&2; exit 1; }

if [ "$(uname -s)" = Darwin ]; then
    app=$out/nyxr.app
    version=${VERSION:-$(awk -F'"' '/^version = / { print $2; exit }' Cargo.toml 2>/dev/null || true)}
    version=${version:-0.0.0}
    mkdir -p "$out"
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Frameworks"
    cp "$bin" "$app/Contents/MacOS/nyxr"
    chmod 755 "$app/Contents/MacOS/nyxr"

    # Calls need opus. An installed app should not depend on where Homebrew happened
    # to be, so it gets a copy. OPUS can name another folder with lib and COPYING.
    for dir in "${OPUS:-}" /opt/homebrew/opt/opus /usr/local/opt/opus; do
        lib=$dir/lib/libopus.0.dylib
        if [ -n "$dir" ] && [ -f "$lib" ]; then
            cp "$lib" "$app/Contents/Frameworks/libopus.0.dylib"
            chmod 755 "$app/Contents/Frameworks/libopus.0.dylib"
            [ ! -f "$dir/COPYING" ] || cp "$dir/COPYING" "$app/Contents/Resources/opus.LICENSE"
            break
        fi
    done
    for f in THIRD-PARTY.txt THIRD-PARTY-rust.html; do
        [ ! -f "$f" ] || cp "$f" "$app/Contents/Resources/"
    done
    cp LICENSE "$app/Contents/Resources/LICENSE"
    [ ! -f assets/voice.LICENSE ] || cp assets/voice.LICENSE "$app/Contents/Resources/voice.LICENSE"
    [ ! -f assets/twemoji.LICENSE ] || cp assets/twemoji.LICENSE "$app/Contents/Resources/twemoji.LICENSE"
    [ ! -f assets/fluxer-sounds/LICENSE.txt ] || cp assets/fluxer-sounds/LICENSE.txt "$app/Contents/Resources/fluxer-sounds.LICENSE"

    if command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
        tmp=$(mktemp -d)
        trap 'rm -rf "$tmp"' EXIT HUP INT TERM
        set -- 16 32 128 256 512
        mkdir "$tmp/nyxr.iconset"
        for size in "$@"; do
            double=$((size * 2))
            sips -z "$size" "$size" -s format png "$icon" --out "$tmp/nyxr.iconset/icon_${size}x${size}.png" >/dev/null
            sips -z "$double" "$double" -s format png "$icon" --out "$tmp/nyxr.iconset/icon_${size}x${size}@2x.png" >/dev/null
        done
        iconutil -c icns -o "$app/Contents/Resources/nyxr.icns" "$tmp/nyxr.iconset"
        rm -rf "$tmp"
        trap - EXIT HUP INT TERM
    fi

    cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleDisplayName</key><string>nyxr</string>
    <key>CFBundleExecutable</key><string>nyxr</string>
    <key>CFBundleIconFile</key><string>nyxr.icns</string>
    <key>CFBundleIdentifier</key><string>com.github.lumice.nyxr</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>nyxr</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleURLTypes</key>
    <array><dict>
        <key>CFBundleURLName</key><string>com.github.lumice.nyxr.fluxer</string>
        <key>CFBundleTypeRole</key><string>Viewer</string>
        <key>CFBundleURLSchemes</key><array><string>fluxer</string></array>
    </dict></array>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAudioCaptureUsageDescription</key><string>nyxr shares audio from other apps only when you include sound with your screen.</string>
    <key>NSCameraUsageDescription</key><string>nyxr uses your camera when you turn it on in a call.</string>
    <key>NSMicrophoneUsageDescription</key><string>nyxr uses your microphone for calls, voice messages and microphone tests.</string>
</dict>
</plist>
EOF

    # An ad-hoc signature does not replace notarisation, but Apple silicon runs
    # nothing unsigned, and notifications need the app's name in it.
    [ ! -f "$app/Contents/Frameworks/libopus.0.dylib" ] ||
        codesign --force --sign - "$app/Contents/Frameworks/libopus.0.dylib"
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
    echo "Installed to $app"
    exit
fi

install -Dm755 "$bin" "$prefix/bin/nyxr"
picture=$prefix/share/icons/hicolor/scalable/apps/nyxr.svg
install -Dm644 "$icon" "$picture"
entry=$prefix/share/applications/nyxr.desktop
install -Dm644 nyxr.desktop "$entry"
# Many desktops don't look for programs in ~/.local/bin, even if the terminal does, and KDE
# may not see a new icon before the next login. So the menu gets both with their whole path.
# Under /usr the names are enough, also for packages that are put together elsewhere.
case $prefix in
    */usr | */usr/local | *[\"\$\`\\]*) ;;
    *)
        exe=$(printf %s "$prefix/bin/nyxr" | sed 's/%/%%/g')
        while IFS= read -r line; do
            case $line in
                Exec=*) printf 'Exec="%s" %%u\n' "$exe" ;;
                Icon=*) printf 'Icon=%s\n' "$picture" ;;
                *) printf '%s\n' "$line" ;;
            esac
        done < nyxr.desktop > "$entry"
        ;;
esac
echo "Installed to $prefix"

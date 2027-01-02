#!/usr/bin/env bash
# Builds the Android app: tools/android.sh [x86_64|arm64] [debug|release]
# Needs Android's SDK with build-tools, a platform and the NDK, CMake, a JDK and Rust
# with the target. It lands in target/android/.
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${1:-arm64} mode=${2:-release}
case $arch in
    x86_64) target=x86_64-linux-android abi=x86_64 ;;
    arm64) target=aarch64-linux-android abi=arm64-v8a ;;
    *) echo "x86_64 or arm64" >&2; exit 2 ;;
esac
sdk=${ANDROID_HOME:-$HOME/Android/Sdk}
newest() { printf '%s\n' "$1"/* | sort -V | tail -1; }
tools=$(newest "$sdk/build-tools") platform=$(newest "$sdk/platforms")/android.jar
ndk=${ANDROID_NDK_HOME:-$(newest "$sdk/ndk")}
bin=$(newest "$ndk/toolchains/llvm/prebuilt")/bin
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
IFS=. read -r a b c <<<"$version"

api=30 up=$(tr a-z- A-Z_ <<<"$target") low=${target//-/_}
# opusic-sys picks the ABI from Cargo's target and uses the NDK's CMake toolchain.
export ANDROID_NDK_HOME="$ndk" ANDROID_PLATFORM=android-$api ANDROID_STL=none
if ! command -v cmake >/dev/null; then
    export PATH="$(newest "$sdk/cmake")/bin:$PATH"
fi
export "CC_$low=$bin/$target$api-clang" "AR_$low=$bin/llvm-ar"
export "CARGO_TARGET_${up}_LINKER=$bin/$target$api-clang"
# Newer phones have pages of 16 KB.
export "CARGO_TARGET_${up}_RUSTFLAGS=-Clink-arg=-Wl,-z,max-page-size=16384"
profile=()
[ "$mode" = debug ] || profile=(--release)
out=${CARGO_TARGET_DIR:-$PWD/target}
# Android loads a library instead of starting a program. The same source builds as one from
# a second Cargo.toml, so that no other build has to make it too.
crate=$out/android/crate
rm -rf "$crate"
mkdir -p "$crate"
ln -s "$PWD"/{src,assets,themes,vendor,tests,build.rs,CHANGELOG.md} "$crate"
cp Cargo.lock "$crate"
{ cat Cargo.toml; printf '\n[lib]\npath = "src/main.rs"\ncrate-type = ["cdylib"]\n'; } >"$crate/Cargo.toml"
CARGO_TARGET_DIR=$out cargo build --manifest-path "$crate/Cargo.toml" --locked --lib --target "$target" "${profile[@]}"

lib=$out/$target/$mode/libnyxr.so
work=$out/android/$arch-$mode
rm -rf "$work"
mkdir -p "$work/lib/$abi" "$work/classes" "$work/res/mipmap-xxxhdpi"
cp "$lib" "$work/lib/$abi/libnyxr.so"
"$bin/llvm-strip" --strip-debug "$work/lib/$abi/libnyxr.so"
cp -R android/res/. "$work/res/"
# The largest picture in the icon is a PNG already.
python3 - assets/nyxr.ico "$work/res/mipmap-xxxhdpi/icon.png" <<'PY'
import struct, sys
b = open(sys.argv[1], "rb").read()
all = [struct.unpack_from("<BBBBHHII", b, 6 + 16 * i) for i in range(struct.unpack_from("<H", b, 4)[0])]
size, at = max((e[6:] for e in all if b[e[7]:e[7] + 4] == b"\x89PNG"), key=lambda e: e[0])
open(sys.argv[2], "wb").write(b[at:at + size])
PY
"${JAVA_HOME:+$JAVA_HOME/bin/}javac" -nowarn -Xlint:-options --release 11 -cp "$platform" -d "$work/classes" $(find android/java -name '*.java')
"$tools/d8" --release --min-api $api --lib "$platform" --output "$work" $(find "$work/classes" -name '*.class')
"$tools/aapt2" compile --dir "$work/res" -o "$work/res.zip"
flags=()
[ "$mode" = debug ] && flags=(--debug-mode)
"$tools/aapt2" link "${flags[@]}" -I "$platform" --manifest android/AndroidManifest.xml \
    --version-code $((a * 1000000 + b * 1000 + c)) --version-name "$version" -o "$work/bare.apk" "$work/res.zip"
zip -q "$work/bare.apk" assets/twemoji.LICENSE
(cd "$work" && zip -q -0 bare.apk "lib/$abi/libnyxr.so" && zip -q bare.apk classes.dex)
"$tools/zipalign" -f -P 16 4 "$work/bare.apk" "$work/aligned.apk"
# Without a key of its own it can be tried, but not published.
key=${NYXR_KEYSTORE:-$out/android/try.keystore}
if [ ! -e "$key" ]; then
    keytool -genkeypair -keystore "$key" -storepass android -alias nyxr -dname CN=nyxr \
        -keyalg RSA -keysize 2048 -validity 10000 2>/dev/null
fi
"$tools/apksigner" sign --ks "$key" --ks-pass "${NYXR_KEYPASS:-pass:android}" \
    --out "$out/android/nyxr-$abi.apk" "$work/aligned.apk"
rm -rf "$work"
ls -l "$out/android/nyxr-$abi.apk"

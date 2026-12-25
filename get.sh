#!/bin/sh
# Downloads the newest release of nyxr for Linux and installs it for the current
# user, or under PREFIX when it is set:
#   curl -fsSL https://raw.githubusercontent.com/Lumice/nyxr/main/get.sh | sh
set -eu

fail() {
    echo "nyxr: $*" >&2
    exit 1
}

# Everything is in here, so that half a download of this script does nothing.
main() {
    site=https://github.com/Lumice/nyxr/releases
    [ "$(uname -sm)" = "Linux x86_64" ] || fail "there are only releases for Linux on x86_64 here. Others are at $site"
    for tool in curl tar gzip sha256sum mktemp install; do
        command -v "$tool" >/dev/null || fail "this needs $tool"
    done
    prefix=${PREFIX:-${HOME:+$HOME/.local}}
    [ -n "$prefix" ] || fail "there is no HOME. Set PREFIX to where it should go"
    # The address of the newest release leads to the one with its number.
    tag=$(curl -fsSLI --proto '=https' -o /dev/null -w '%{url_effective}' "$site/latest") || fail "can't reach $site"
    tag=${tag##*/}
    case $tag in v[0-9]*) ;; *) fail "found no release at $site" ;; esac

    name=nyxr-$tag-x86_64-linux
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    echo "Downloading nyxr ${tag#v}"
    for file in "$name.tar.gz" "$name.tar.gz.sha256"; do
        curl -fsSL --proto '=https' -o "$tmp/$file" "$site/download/$tag/$file" || fail "could not download $file"
    done
    (cd "$tmp" && sha256sum -c "$name.tar.gz.sha256" >/dev/null 2>&1) || fail "the download is damaged. Try again"
    tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
    "$tmp/$name/nyxr" --version >/dev/null || fail "this release doesn't run on your system. You can build it: https://github.com/Lumice/nyxr#install"
    PREFIX=$prefix sh "$tmp/$name/install.sh"

    case $prefix in /*) ;; *) prefix=$PWD/$prefix ;; esac
    bin=${prefix%/}/bin
    case :$PATH: in *:"$bin":*) ;; *) echo "$bin is not in your PATH, so start nyxr from the menu of your desktop, or add it" ;; esac
}
main

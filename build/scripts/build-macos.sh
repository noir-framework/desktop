#!/usr/bin/env bash
# Builds one app for macOS (Apple Silicon) as a .app, natively on a Mac (no Docker):
#
#   build/scripts/build-macos.sh <app desktop dir>     e.g. examples/hello, ../myapp/desktop
#   PHP_PREFIX=~/php-zts                               the PHP of build/scripts/php-macos.sh (this default)
#   SKIP_STAGE=1                                       reuse app.phar (only PHP and the shell again)
#   TAURI="npx --yes @tauri-apps/cli@2.13.1"           the Tauri CLI (default: cargo tauri)
#   PHP_EXTENSIONS="pdo_sqlite mbstring"              instead of desktop.conf's (CI builds hello with all of them)
#   PUBLISHER=… COPYRIGHT=… APP_BUILD_X=… TAURI_CONFIG=… UNSEALED=1   as for build-linux.sh
#
# A first step of the port (docs/macos-port.md), for CI and testing, **not for shipping yet**: it is ad-hoc signed
# only (no Developer ID, no notarization), and PHP's libraries are built for the Mac it runs on (php-macos.sh).
#
#   1. <dir>/build/app.phar: the app staged and packed natively (stage-app.sh with this PHP; composer when the app has
#      a composer.json)
#   2. <dir>/build/php-macos (php/ once installed): libphp.dylib, PHP_EXTENSIONS (desktop.conf) from the extension
#      dir, the CA bundle, no php.ini, and in lib/ every library they load that is not the system's (Homebrew's),
#      each import rewritten to @loader_path, so nothing outside the app is loaded (checked: otool -L)
#   3. <dir>/build/frontend: the loading page; the app's icons when it has none yet
#   4. <dir>/build/libnoirapi.dylib (crates/noirapi-php), its libphp import rewritten to @loader_path/php/libphp.dylib
#      (the copy next to it, which the shell preloads by its full path)
#   5. every library ad-hoc signed again (install_name_tool breaks the linker's signature, and Apple Silicon runs no
#      unsigned code), *then* <dir>/build/integrity: the SHA-256 of app.phar, libnoirapi.dylib and every file in
#      php/, compiled into the app and checked at every launch
#   6. the app's Tauri crate, compiled and bundled as <productName>.app -> <dir>/dist/: the files in
#      Contents/Resources (Tauri's resource dir on macOS)
set -euo pipefail

SHELL_REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
DESKTOP=$(cd "${1:?usage: build-macos.sh <app desktop dir>}" && pwd)
ENV_PUBLISHER=${PUBLISHER:-}
ENV_COPYRIGHT=${COPYRIGHT:-}
ENV_EXTENSIONS=${PHP_EXTENSIONS-unset}
# shellcheck source=/dev/null
source "$DESKTOP/desktop.conf"
PUBLISHER=${ENV_PUBLISHER:-${PUBLISHER:-}}
COPYRIGHT=${ENV_COPYRIGHT:-${COPYRIGHT:-}}
if [ "$ENV_EXTENSIONS" != unset ]; then
    PHP_EXTENSIONS=$ENV_EXTENSIONS
fi
# shellcheck source=extensions.sh
source "$(dirname "${BASH_SOURCE[0]}")/extensions.sh"
# shellcheck source=app-name.sh
source "$(dirname "${BASH_SOURCE[0]}")/app-name.sh"
# shellcheck source=clean-tree.sh
source "$(dirname "${BASH_SOURCE[0]}")/clean-tree.sh"
clean_tree "$SHELL_REPO"
PHP_EXTENSIONS=$(with_baseline_extensions ${PHP_EXTENSIONS:-})
if [ -z "$PUBLISHER" ]; then
    echo "no publisher: set PUBLISHER in $DESKTOP/desktop.conf or in the environment" >&2
    exit 1
fi
COPYRIGHT=${COPYRIGHT:-"Copyright © $(date +%Y) $PUBLISHER"}
PHP_PREFIX=${PHP_PREFIX:-$HOME/php-zts}
export PHP_CONFIG="$PHP_PREFIX/bin/php-config"
read -r -a TAURI <<< "${TAURI:-cargo tauri}"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$SHELL_REPO/target}
BUILD="$DESKTOP/build"

if [ ! -x "$PHP_CONFIG" ]; then
    echo "no PHP in $PHP_PREFIX: build it first (build/scripts/php-macos.sh $PHP_PREFIX)" >&2
    exit 1
fi

sign() { codesign --force --sign - "$@"; }

if [ -z "${SKIP_STAGE:-}" ]; then
    echo "== app.phar (stage-app.sh)"
    PHP_BIN="$PHP_PREFIX/bin/php" "$SHELL_REPO/build/scripts/stage-app.sh" "$DESKTOP"
fi

echo "== PHP for macOS [${PHP_EXTENSIONS:-}] -> build/php-macos"
PHP_OUT="$BUILD/php-macos"
rm -rf "$PHP_OUT"
mkdir -p "$PHP_OUT/ext"
cp "$PHP_PREFIX/lib/libphp.dylib" "$PHP_OUT/"
install_name_tool -id @loader_path/libphp.dylib "$PHP_OUT/libphp.dylib"
EXT_DIR=$("$PHP_CONFIG" --extension-dir)
for ext in ${PHP_EXTENSIONS:-}; do
    if [ ! -f "$EXT_DIR/$ext.so" ]; then
        echo "PHP_EXTENSIONS: no $ext.so in $EXT_DIR (built in, or not built by php-macos.sh?)" >&2
        exit 1
    fi
    cp "$EXT_DIR/$ext.so" "$PHP_OUT/ext/"
done
# the CA bundle, for when the system's cannot be used (the shell prefers the system's: settings::ca_bundle)
(cd "$SHELL_REPO/build/ca" && shasum -a 256 -c --quiet cacert.pem.sha256)
cp "$SHELL_REPO/build/ca/cacert.pem" "$PHP_OUT/cacert.pem"

# The libraries libphp and the extensions load, and theirs, into php/lib/: every import that is not the system's
# (/usr/lib, /System) is copied once and rewritten to @loader_path, relative to the file that imports it.
imports() { # the libraries a file imports, without its own install name
    local id
    id=$(otool -D "$1" | sed -n 2p)
    otool -L "$1" | tail -n +2 | awk '{ print $1 }' | grep -vxF -- "${id:-/none}" || true
}
local_path() { # file -> the @loader_path form of php/<rel>, from that file's folder
    local from=$1 rel=$2
    case "${from#"$PHP_OUT"/}" in
        */*) echo "@loader_path/../$rel" ;; # in lib/ or ext/
        *) echo "@loader_path/$rel" ;;     # libphp.dylib
    esac
}
from_rpath() { # an @rpath/<name> import of the original file $1 -> the file dyld would load, by that file's rpaths
    local source=$1 name=${2#@rpath/} rpath dir
    while read -r rpath; do
        dir=${rpath/#@loader_path/$(dirname "$source")}
        if [ -f "$dir/$name" ]; then
            echo "$dir/$name"
            return
        fi
    done < <(otool -l "$source" | awk '/cmd LC_RPATH/ { getline; getline; print $2 }')
    if [ -f "$(dirname "$source")/$name" ]; then
        echo "$(dirname "$source")/$name"
        return
    fi
    echo "$source imports $2: not found by its rpaths" >&2
    exit 1
}
mkdir -p "$PHP_OUT/lib"
queue=("$PHP_OUT/libphp.dylib")
sources=("$PHP_PREFIX/lib/libphp.dylib")
for ext in "$PHP_OUT"/ext/*.so; do
    [ -f "$ext" ] || continue
    queue+=("$ext")
    sources+=("$EXT_DIR/$(basename "$ext")")
done
i=0
while [ "$i" -lt "${#queue[@]}" ]; do
    file=${queue[$i]}
    source=${sources[$i]}
    source_dir=$(dirname "$source")
    i=$((i + 1))
    for import in $(imports "$file"); do
        case "$import" in
            /usr/lib/* | /System/*) continue ;;
            @loader_path/*) from="$source_dir/${import#@loader_path/}" ;;
            @rpath/*) from=$(from_rpath "$source" "$import") ;;
            @executable_path/*)
                echo "$file imports $import: no rule for it here" >&2
                exit 1 ;;
            *) from=$import ;;
        esac
        name=$(basename "$import")
        if [ "$name" = libphp.dylib ]; then
            install_name_tool -change "$import" "$(local_path "$file" libphp.dylib)" "$file"
            continue
        fi
        if [ ! -f "$PHP_OUT/lib/$name" ]; then
            cp "$(realpath "$from")" "$PHP_OUT/lib/$name"
            chmod u+w "$PHP_OUT/lib/$name"
            install_name_tool -id "@loader_path/$name" "$PHP_OUT/lib/$name"
            queue+=("$PHP_OUT/lib/$name")
            sources+=("$(realpath "$from")")
        fi
        if [ "$file" = "$PHP_OUT/lib/$name" ]; then
            continue
        fi
        if [ "${file%/*}" = "$PHP_OUT/lib" ]; then
            install_name_tool -change "$import" "@loader_path/$name" "$file"
        else
            install_name_tool -change "$import" "$(local_path "$file" "lib/$name")" "$file"
        fi
    done
done
echo "== php/lib: $(find "$PHP_OUT/lib" -type f | wc -l | tr -d ' ') libraries"
find "$PHP_OUT" \( -name '*.dylib' -o -name '*.so' \) -print0 | xargs -0 codesign --force --sign - 2> /dev/null

APP_NAME=$(sed -n 's/^ *"productName": *"\([^"]*\)".*/\1/p' "$DESKTOP/src-tauri/tauri.conf.json" | head -1)
rm -rf "$BUILD/frontend"
mkdir -p "$BUILD/frontend"
if [ -f "$DESKTOP/frontend/index.html" ]; then
    cp -a "$DESKTOP/frontend/." "$BUILD/frontend/"
else
    with_app_name "$APP_NAME" "$SHELL_REPO/build/templates/frontend/index.html" html > "$BUILD/frontend/index.html"
fi
if [ ! -f "$DESKTOP/src-tauri/icons/32x32.png" ]; then
    echo "== icons from assets/icon-source.png"
    (cd "$DESKTOP/src-tauri" && "${TAURI[@]}" icon ../assets/icon-source.png -o icons > /dev/null)
fi

echo "== libnoirapi.dylib (crates/noirapi-php)"
# with the key of the encrypted PHP of this app.phar, or none (build.sh)
SOURCE_KEY=
[ ! -f "$DESKTOP/build/source-key" ] || SOURCE_KEY=$(cat "$DESKTOP/build/source-key")
(cd "$SHELL_REPO" && NOIRAPI_SOURCE_KEY=$SOURCE_KEY cargo build --release --locked -p noirapi-php)
cp "$CARGO_TARGET_DIR/release/libnoirapi.dylib" "$BUILD/libnoirapi.dylib"
LINKED=$(otool -L "$BUILD/libnoirapi.dylib" | awk '/libphp/ { print $1 }')
if [ -z "$LINKED" ]; then
    echo "libnoirapi.dylib does not import libphp" >&2
    exit 1
fi
install_name_tool -id @loader_path/libnoirapi.dylib -change "$LINKED" @loader_path/php/libphp.dylib "$BUILD/libnoirapi.dylib"
sign "$BUILD/libnoirapi.dylib"

# nothing may be loaded from outside the app but the system's own libraries
outside=$(find "$BUILD/libnoirapi.dylib" "$PHP_OUT" \( -name '*.dylib' -o -name '*.so' \) -print0 \
    | xargs -0 -n1 sh -c 'otool -L "$0" | tail -n +2 | awk -v f="$0" "{ print f \": \" \$1 }"' \
    | grep -vE ': (/usr/lib/|/System/|@loader_path/)' || true)
if [ -n "$outside" ]; then
    echo "libraries loaded from outside the app:" >&2
    echo "$outside" >&2
    exit 1
fi
# one OpenSSL: two majors (PHP's openssl.so against one, Homebrew's curl against the other) is a build mistake
majors=$(find "$PHP_OUT/lib" -name 'libssl.*.dylib' | sed 's#.*/libssl\.\([0-9]*\)\.dylib#\1#' | sort -u)
if [ "$(echo "$majors" | grep -c .)" -gt 1 ]; then
    echo "more than one OpenSSL in the bundle: libssl $(echo "$majors" | tr '\n' ' ')" >&2
    exit 1
fi

cd "$BUILD"
if [ -n "${UNSEALED:-}" ]; then
    : > integrity
else
    {
        shasum -a 256 app.phar libnoirapi.dylib
        find php-macos -type f | LC_ALL=C sort | tr '\n' '\0' | xargs -0 shasum -a 256 | sed 's#  php-macos/#  php/#'
    } > integrity
fi
echo "== integrity: $(wc -l < integrity | tr -d ' ') files"

# the macOS files instead of the Windows ones (a JSON merge patch over tauri.conf.json: null removes a key), the
# publisher, and the caller's TAURI_CONFIG last
MACOS_CONFIG=$(cat <<EOF
{"bundle": {"publisher": "$PUBLISHER", "copyright": "$COPYRIGHT",
  "resources": {"../build/noirapi.dll": null, "../build/php-win/": null,
    "../build/libnoirapi.dylib": "libnoirapi.dylib", "../build/php-macos/": "php/", "../build/app.phar": "app.phar"}}}
EOF
)

echo "== compile $BIN_NAME for macOS and bundle the .app"
cd "$DESKTOP/src-tauri"
rm -rf "$CARGO_TARGET_DIR/release/bundle/macos"
"${TAURI[@]}" build --bundles app --config "$MACOS_CONFIG" ${TAURI_CONFIG:+--config "$TAURI_CONFIG"}

mkdir -p "$DESKTOP/dist"
rm -rf "$DESKTOP/dist"/*.app
cp -R "$CARGO_TARGET_DIR/release/bundle/macos/"*.app "$DESKTOP/dist/"
echo "== done"
ls -d "$DESKTOP/dist"/*.app

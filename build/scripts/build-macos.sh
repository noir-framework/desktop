#!/usr/bin/env bash
# Builds one app for macOS (Apple Silicon) as a .app, natively on a Mac (no Docker):
#
#   build/scripts/build-macos.sh <app desktop dir>     e.g. examples/hello, ../myapp/desktop
#   PHP_PREFIX=~/php-zts                               the PHP of build/scripts/php-macos.sh (this default)
#   SKIP_STAGE=1                                       reuse app.phar (only PHP and the shell again)
#   TAURI="npx --yes @tauri-apps/cli@2.12.6"           the Tauri CLI (default: cargo tauri)
#   PUBLISHER=… COPYRIGHT=… APP_BUILD_X=… TAURI_CONFIG=… UNSEALED=1   as for build-linux.sh
#
# A first step of the port (docs/macos-port.md), for CI and testing, **not for shipping yet**: PHP's own libraries
# stay Homebrew's (in /opt/homebrew), and the build is ad-hoc signed only (no Developer ID, no notarization).
#
#   1. <dir>/build/app.phar: the app staged and packed natively (stage-app.sh with this PHP; composer when the app has
#      a composer.json)
#   2. <dir>/build/php-macos (php/ once installed): libphp.dylib, PHP_EXTENSIONS (desktop.conf) from the extension
#      dir, the CA bundle, no php.ini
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
# shellcheck source=/dev/null
source "$DESKTOP/desktop.conf"
PUBLISHER=${ENV_PUBLISHER:-${PUBLISHER:-}}
COPYRIGHT=${ENV_COPYRIGHT:-${COPYRIGHT:-}}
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
install_name_tool -id @rpath/libphp.dylib "$PHP_OUT/libphp.dylib"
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
find "$PHP_OUT" \( -name '*.dylib' -o -name '*.so' \) -print0 | xargs -0 codesign --force --sign -

APP_NAME=$(sed -n 's/^ *"productName": *"\([^"]*\)".*/\1/p' "$DESKTOP/src-tauri/tauri.conf.json" | head -1)
rm -rf "$BUILD/frontend"
mkdir -p "$BUILD/frontend"
if [ -f "$DESKTOP/frontend/index.html" ]; then
    cp -a "$DESKTOP/frontend/." "$BUILD/frontend/"
else
    sed "s/{{APP_NAME}}/$APP_NAME/g" "$SHELL_REPO/build/templates/frontend/index.html" > "$BUILD/frontend/index.html"
fi
if [ ! -f "$DESKTOP/src-tauri/icons/32x32.png" ]; then
    echo "== icons from assets/icon-source.png"
    (cd "$DESKTOP/src-tauri" && "${TAURI[@]}" icon ../assets/icon-source.png -o icons > /dev/null)
fi

echo "== libnoirapi.dylib (crates/noirapi-php)"
(cd "$SHELL_REPO" && cargo build --release --locked -p noirapi-php)
cp "$CARGO_TARGET_DIR/release/libnoirapi.dylib" "$BUILD/libnoirapi.dylib"
LINKED=$(otool -L "$BUILD/libnoirapi.dylib" | awk '/libphp/ { print $1 }')
if [ -z "$LINKED" ]; then
    echo "libnoirapi.dylib does not import libphp" >&2
    exit 1
fi
install_name_tool -change "$LINKED" @loader_path/php/libphp.dylib "$BUILD/libnoirapi.dylib"
sign "$BUILD/libnoirapi.dylib"
otool -L "$BUILD/libnoirapi.dylib" | sed -n 2,3p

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

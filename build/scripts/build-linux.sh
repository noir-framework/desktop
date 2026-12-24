#!/usr/bin/env bash
# Builds one app's Linux x64 .deb, in Docker, compiled on Debian 12 (it runs on Debian 12+, Ubuntu 23.04+ and the
# like: docs/linux-notes.md):
#
#   build/scripts/build-linux.sh <app desktop dir> [--rebuild]   e.g. ../myapp/desktop
#   SKIP_STAGE=1 build/scripts/build-linux.sh <dir>               reuse app.phar (only PHP and the shell again)
#   PUBLISHER=… COPYRIGHT=… APP_BUILD_X=… TAURI_CONFIG=…          as for build.sh
#
# desktop.conf may set DEB_PACKAGE (e.g. DEB_PACKAGE=myapp): the .deb's package name. Tauri always makes it
# kebab-case of productName ("MyApp" -> my-app) and has no setting for it; productName itself must stay
# (the install folder /usr/lib/<productName>, the menu entry, the Windows installer), so the finished .deb's control
# file is rewritten instead, and the file named <DEB_PACKAGE>_<version>_<arch>.deb.
#
#   1. images: noirapi-desktop-php-linux (PHP compiled from php.net's source), noirapi-desktop-tauri-linux (Rust,
#      Tauri CLI, WebKitGTK on Debian 12, that PHP's headers)
#   2. <dir>/build/app.phar: the app staged and packed, by build.sh's own staging (STAGE_ONLY=1)
#   3. <dir>/build/php-linux (php/ once installed): libphp.so, PHP_EXTENSIONS (desktop.conf) and the libraries they
#      load (php/lib), no php.ini
#   4. <dir>/build/frontend: the loading page; <dir>/build/libnoirapi.so (crates/noirapi-php, linked to that PHP)
#   5. <dir>/build/integrity: the SHA-256 of app.phar, libnoirapi.so and every file in php/, which the app compiles in
#      (ShellConfig::sealed) and checks at every launch before it loads PHP
#   6. the app's Tauri crate, compiled and bundled as a .deb -> <dir>/dist/: the files in /usr/lib/<productName>/
#      (where Tauri's resource dir is on Linux), the exe in /usr/bin, WebKitGTK and GTK as package dependencies
#
# The app's repo and this one must be siblings, as for build.sh.
set -euo pipefail

# shellcheck source=limits.sh
source "$(dirname "${BASH_SOURCE[0]}")/limits.sh"

SHELL_REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
DESKTOP=$(cd "${1:?usage: build-linux.sh <app desktop dir> [--rebuild]}" && pwd)
REBUILD=${2:-}
ENV_PUBLISHER=${PUBLISHER:-}
ENV_COPYRIGHT=${COPYRIGHT:-}
# shellcheck source=/dev/null
source "$DESKTOP/desktop.conf"
# shellcheck source=extensions.sh
source "$(dirname "${BASH_SOURCE[0]}")/extensions.sh"
# shellcheck source=app-name.sh
source "$(dirname "${BASH_SOURCE[0]}")/app-name.sh"
# shellcheck source=clean-tree.sh
source "$(dirname "${BASH_SOURCE[0]}")/clean-tree.sh"
clean_tree "$SHELL_REPO"
PHP_EXTENSIONS=$(with_baseline_extensions ${PHP_EXTENSIONS:-})
# the build's test- containers carry the app's name (limits.sh)
LIMITS_PROJECT=${BIN_NAME:-app}
PUBLISHER=${ENV_PUBLISHER:-${PUBLISHER:-}}
COPYRIGHT=${ENV_COPYRIGHT:-${COPYRIGHT:-}}
if [ -z "$PUBLISHER" ]; then
    echo "no publisher: set PUBLISHER in $DESKTOP/desktop.conf or in the environment" >&2
    exit 1
fi
COPYRIGHT=${COPYRIGHT:-"Copyright © $(date +%Y) $PUBLISHER"}
PHP_IMAGE=noirapi-desktop-php-linux:8.5.14-ts
TAURI_IMAGE=noirapi-desktop-tauri-linux:2.13.1
HOST_IDS=(-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)")

image() { # name dockerfile
    if [ "$REBUILD" = "--rebuild" ] || ! docker image inspect "$1" > /dev/null 2>&1; then
        echo "== docker build $1"
        capped_build -t "$1" -f "$SHELL_REPO/build/docker/$2" "$SHELL_REPO/build/docker"
    fi
}
image "$PHP_IMAGE" php-linux.Dockerfile
image "$TAURI_IMAGE" tauri-linux.Dockerfile

if [ -z "${SKIP_STAGE:-}" ]; then
    echo "== app.phar (build.sh's staging)"
    STAGE_ONLY=1 "$SHELL_REPO/build/scripts/build.sh" "$DESKTOP"
fi

if [ "${ENCRYPT_SOURCE:-}" = 1 ] && [ -z "${PLAIN_SOURCE:-}" ] && [ ! -f "$DESKTOP/build/source-key" ]; then
    echo "ENCRYPT_SOURCE: build/app.phar is not encrypted (no build/source-key): build without SKIP_STAGE" >&2
    exit 1
fi

echo "== PHP for Linux [${PHP_EXTENSIONS:-}] -> build/php-linux"
rm -rf "$DESKTOP/build/php-linux"
mkdir -p "$DESKTOP/build/php-linux"
capped_run php-linux "${HOST_IDS[@]}" -e EXTENSIONS="${PHP_EXTENSIONS:-}" -v "$DESKTOP/build/php-linux:/out" "$PHP_IMAGE"
# the CA bundle, for a system without one of its own (the shell prefers the system's: settings::ca_bundle)
(cd "$SHELL_REPO/build/ca" && sha256sum -c --quiet cacert.pem.sha256)
cp "$SHELL_REPO/build/ca/cacert.pem" "$DESKTOP/build/php-linux/cacert.pem"

APP_NAME=$(sed -n 's/^ *"productName": *"\([^"]*\)".*/\1/p' "$DESKTOP/src-tauri/tauri.conf.json" | head -1)
rm -rf "$DESKTOP/build/frontend"
mkdir -p "$DESKTOP/build/frontend"
if [ -f "$DESKTOP/frontend/index.html" ]; then
    cp -a "$DESKTOP/frontend/." "$DESKTOP/build/frontend/"
else
    with_app_name "$APP_NAME" "$SHELL_REPO/build/templates/frontend/index.html" html > "$DESKTOP/build/frontend/index.html"
fi

# the app's icons, made from its source image when it has none yet (generated, not committed), as build.sh does
if [ ! -f "$DESKTOP/src-tauri/icons/32x32.png" ]; then
    echo "== icons from assets/icon-source.png"
    capped_run icons "${HOST_IDS[@]}" -v "$DESKTOP:/src" "$TAURI_IMAGE" sh -c '
        cd /src/src-tauri && cargo tauri icon ../assets/icon-source.png -o icons > /dev/null \
        && chown -R "$HOST_UID:$HOST_GID" icons'
fi

PARENT=$(dirname "$SHELL_REPO")
case "$DESKTOP" in
    "$PARENT"/*) ;;
    *) echo "$DESKTOP is not next to $SHELL_REPO (both must be under $PARENT)" >&2; exit 1 ;;
esac
SHELL_REL=${SHELL_REPO#"$PARENT"/}
APP_REL=${DESKTOP#"$PARENT"/}
COPY=("$SHELL_REL/Cargo.toml" "$SHELL_REL/Cargo.lock" "$SHELL_REL/rustfmt.toml" "$SHELL_REL/clippy.toml" "$SHELL_REL/crates"
    "$APP_REL/src-tauri" "$APP_REL/build/frontend" "$APP_REL/build/build-id" "$APP_REL/build/php-linux"
    "$APP_REL/build/app.phar")
for member in "$SHELL_REPO"/examples/*/src-tauri; do
    COPY+=("${member#"$PARENT"/}")
done
# the two repos and nothing beside them, as build.sh
SOURCES=(-v "$SHELL_REPO:/src/$SHELL_REL:ro")
case "$DESKTOP" in "$SHELL_REPO"/*) ;; *) SOURCES+=(-v "$DESKTOP:/src/$APP_REL:ro") ;; esac
APP_BUILD_ENV=()
while IFS='=' read -r name _; do
    case "$name" in APP_BUILD_*) APP_BUILD_ENV+=(-e "$name") ;; esac
done < <(env)

# the Linux files instead of the Windows ones (a JSON merge patch over tauri.conf.json: null removes a key), the
# publisher, and the caller's TAURI_CONFIG last
LINUX_CONFIG=$(cat <<EOF
{"bundle": {"publisher": "$PUBLISHER", "copyright": "$COPYRIGHT",
  "resources": {"../build/noirapi.dll": null, "../build/php-win/": null,
    "../build/libnoirapi.so": "libnoirapi.so", "../build/php-linux/": "php/", "../build/app.phar": "app.phar"},
  "linux": {"deb": {"section": "utils"}}}}
EOF
)

echo "== compile $BIN_NAME for Linux x64 (Debian 12) and bundle the .deb"
mkdir -p "$DESKTOP/dist"
rm -f "$DESKTOP/dist"/*.deb # only this build's package, whatever an earlier one was named
capped_run build-linux "${HOST_IDS[@]}" \
    -e SHELL_REL="$SHELL_REL" -e APP_REL="$APP_REL" -e BIN_NAME="$BIN_NAME" -e COPY="${COPY[*]}" \
    -e LINUX_CONFIG="$LINUX_CONFIG" -e USER_TAURI_CONFIG="${TAURI_CONFIG:-}" -e UNSEALED="${UNSEALED:-}" \
    -e DEB_PACKAGE="${DEB_PACKAGE:-}" \
    "${APP_BUILD_ENV[@]}" \
    "${SOURCES[@]}" \
    -v "$DESKTOP/dist:/out" \
    -v noirapi-desktop-cargo-registry:/usr/local/cargo/registry \
    -v noirapi-desktop-target-linux:/target \
    "$TAURI_IMAGE" sh -euc '
        # one Linux build at a time on the shared target volume (as build.sh does for Windows)
        exec 9> /target/.build.lock
        if ! flock -n 9; then
            echo "== another app is being built on the shared Linux target volume: waiting for it"
            flock 9
        fi
        export CARGO_TARGET_DIR=/target
        mkdir -p /work
        cd /src
        # $COPY: paths without spaces, split on purpose
        tar -cf - --exclude=target --exclude=gen --exclude=dist $COPY | tar -xf - -C /work

        # with the key of the encrypted PHP of this app.phar, or none (build.sh)
        key=
        [ ! -f "/src/$APP_REL/build/source-key" ] || key=$(cat "/src/$APP_REL/build/source-key")
        (cd "/work/$SHELL_REL" && NOIRAPI_SOURCE_KEY=$key cargo build --release --locked -p noirapi-php)
        cp /target/release/libnoirapi.so "/work/$APP_REL/build/libnoirapi.so"
        cd "/work/$APP_REL/build"
        if [ -n "$UNSEALED" ]; then
            : > integrity
        else
            { sha256sum app.phar libnoirapi.so; find php-linux -type f | LC_ALL=C sort | xargs sha256sum | sed "s#  php-linux/#  php/#"; } > integrity
        fi
        echo "== integrity: $(wc -l < integrity) files"

        cd "/work/$APP_REL/src-tauri"
        rm -rf /target/release/bundle/deb
        cargo tauri build --bundles deb --config "$LINUX_CONFIG" ${USER_TAURI_CONFIG:+--config "$USER_TAURI_CONFIG"}
        if [ -n "$DEB_PACKAGE" ]; then
            # the package name Tauri cannot set (see the header): the control file rewritten, owners root as dpkg-deb
            # builds a package for the system
            deb=$(ls /target/release/bundle/deb/*.deb)
            rm -rf /tmp/deb && dpkg-deb -R "$deb" /tmp/deb
            sed -i "s/^Package: .*/Package: $DEB_PACKAGE/" /tmp/deb/DEBIAN/control
            version=$(sed -n "s/^Version: //p" /tmp/deb/DEBIAN/control)
            arch=$(sed -n "s/^Architecture: //p" /tmp/deb/DEBIAN/control)
            dpkg-deb --root-owner-group -Zxz -b /tmp/deb "/out/${DEB_PACKAGE}_${version}_${arch}.deb" > /dev/null
            echo "== package name: $DEB_PACKAGE"
        else
            cp /target/release/bundle/deb/*.deb /out/
        fi
        chown -R "$HOST_UID:$HOST_GID" /out'

echo "== done"
ls -la "$DESKTOP/dist"/*.deb

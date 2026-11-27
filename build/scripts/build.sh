#!/usr/bin/env bash
# Builds one app's Windows x64 installer, on Linux, in Docker:
#
#   build/scripts/build.sh <app desktop dir> [--rebuild]     e.g. ../myapp/desktop, examples/hello
#   SKIP_STAGE=1 build/scripts/build.sh <dir>                only recompile the shell (reuse app.phar, php-win)
#
#   1. images: noirapi-desktop-tauri (Rust, cargo-xwin, Tauri CLI, NSIS, the gate's tools) and
#      noirapi-desktop-php-win (the official PHP build); --rebuild builds them again
#   2. <dir>/build/php-win: php.exe, php8.dll and PHP_EXTENSIONS (desktop.conf), no php.ini
#   3. <dir>/build/app.phar: the app, staged and sealed (stage-app.sh)
#   4. <dir>/build/frontend (the loading page) and build/windows/hooks.nsh, unless the app has its own
#   5. cross-compile the app's Tauri crate and bundle the NSIS installer -> <dir>/dist/
#
# The app's repo and this one must be siblings (e.g. ~/src/myapp and ~/src/noirapi-desktop): the app's crate depends on
# crates/noirapi-shell by a relative path, which the container keeps.
#
# From an earlier app's desktop/build.sh (2026-11-27).
set -euo pipefail

# shellcheck source=limits.sh
source "$(dirname "${BASH_SOURCE[0]}")/limits.sh"

SHELL_REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
DESKTOP=$(cd "${1:?usage: build.sh <app desktop dir> [--rebuild]}" && pwd)
REBUILD=${2:-}
# shellcheck source=/dev/null
source "$DESKTOP/desktop.conf"
TAURI_IMAGE=noirapi-desktop-tauri:2.12.6
PHP_IMAGE=noirapi-desktop-php-win:8.5.13
TARGET=x86_64-pc-windows-msvc
HOST_IDS=(-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)")

image() { # name dockerfile
    if [ "$REBUILD" = "--rebuild" ] || ! docker image inspect "$1" > /dev/null 2>&1; then
        echo "== docker build $1"
        docker build -t "$1" -f "$SHELL_REPO/build/docker/$2" "$SHELL_REPO/build/docker"
    fi
}

image "$TAURI_IMAGE" tauri.Dockerfile
image "$PHP_IMAGE" php.Dockerfile

if [ -z "${SKIP_STAGE:-}" ]; then
    echo "== PHP for Windows [${PHP_EXTENSIONS:-}] -> build/php-win"
    rm -rf "$DESKTOP/build/php-win"
    mkdir -p "$DESKTOP/build/php-win"
    docker run --rm "${LIMITS[@]}" "${HOST_IDS[@]}" -e EXTENSIONS="${PHP_EXTENSIONS:-}" -v "$DESKTOP/build/php-win:/out" "$PHP_IMAGE"

    "$SHELL_REPO/build/scripts/stage-app.sh" "$DESKTOP"
fi

APP_NAME=$(php8.5 -r 'echo json_decode(file_get_contents($argv[1]), true)["productName"];' "$DESKTOP/src-tauri/tauri.conf.json")
rm -rf "$DESKTOP/build/frontend" "$DESKTOP/build/windows"
mkdir -p "$DESKTOP/build/frontend" "$DESKTOP/build/windows"
if [ -f "$DESKTOP/frontend/index.html" ]; then
    cp -a "$DESKTOP/frontend/." "$DESKTOP/build/frontend/"
else
    sed "s/{{APP_NAME}}/$APP_NAME/g" "$SHELL_REPO/build/templates/frontend/index.html" > "$DESKTOP/build/frontend/index.html"
fi
cp "$SHELL_REPO/build/templates/windows/hooks.nsh" "$DESKTOP/build/windows/hooks.nsh"

if [ ! -f "$DESKTOP/src-tauri/icons/icon.ico" ]; then
    echo "== icons from assets/icon-source.png"
    docker run --rm "${LIMITS[@]}" "${HOST_IDS[@]}" -v "$DESKTOP:/src" "$TAURI_IMAGE" sh -c '
        cd /src/src-tauri && cargo tauri icon ../assets/icon-source.png -o icons > /dev/null \
        && chown -R "$HOST_UID:$HOST_GID" icons'
fi

# the two repos at the same relative places inside the container
PARENT=$(dirname "$SHELL_REPO")
case "$DESKTOP" in
    "$PARENT"/*) ;;
    *) echo "$DESKTOP is not next to $SHELL_REPO (both must be under $PARENT)" >&2; exit 1 ;;
esac
SHELL_REL=${SHELL_REPO#"$PARENT"/}
APP_REL=${DESKTOP#"$PARENT"/}
# what goes into the container, and the lock file that pins the app's build: its own, or the workspace's for an app
# inside this repo (a workspace member, so every member's manifest has to be there: all of examples/)
COPY=("$SHELL_REL/Cargo.toml" "$SHELL_REL/Cargo.lock" "$SHELL_REL/rustfmt.toml" "$SHELL_REL/clippy.toml" "$SHELL_REL/crates")
case "$DESKTOP" in
    "$SHELL_REPO"/*)
        LOCK_REL="$SHELL_REL/Cargo.lock"
        COPY+=("$SHELL_REL/examples")
        ;;
    *)
        LOCK_REL="$APP_REL/src-tauri/Cargo.lock"
        COPY+=("$APP_REL/src-tauri" "$APP_REL/build/frontend" "$APP_REL/build/windows" "$APP_REL/build/build-id"
            "$APP_REL/build/php-win" "$APP_REL/build/app.phar")
        ;;
esac

echo "== cross-compile $BIN_NAME for $TARGET and bundle NSIS"
mkdir -p "$DESKTOP/dist"
# sources are copied into the container (Tauri writes src-tauri/gen/ while building); cargo's registry, the MSVC/SDK
# download of cargo-xwin and the target dir stay in named volumes between builds
docker run --rm "${LIMITS[@]}" "${HOST_IDS[@]}" \
    -e TARGET="$TARGET" -e SHELL_REL="$SHELL_REL" -e APP_REL="$APP_REL" -e LOCK_REL="$LOCK_REL" -e BIN_NAME="$BIN_NAME" \
    -e COPY="${COPY[*]}" \
    -v "$PARENT:/src:ro" \
    -v "$DESKTOP/dist:/out" \
    -v noirapi-desktop-cargo-registry:/usr/local/cargo/registry \
    -v noirapi-desktop-xwin-cache:/xwin-cache \
    -v noirapi-desktop-target:/target \
    "$TAURI_IMAGE" sh -euc '
        mkdir -p /work
        cd /src
        # $COPY: paths without spaces, split on purpose
        tar -cf - --exclude=target --exclude=gen --exclude=dist --exclude="build/app" $COPY | tar -xf - -C /work
        cd "/work/$APP_REL/src-tauri"
        # the target volume is shared by every app: drop the bundles of earlier builds, so /out gets only this one
        rm -rf "/target/$TARGET/release/bundle"
        cargo tauri build --runner cargo-xwin --target "$TARGET" --bundles nsis
        rm -rf /out/unpacked && mkdir -p /out/unpacked
        cp /target/$TARGET/release/bundle/nsis/*.exe /out/
        # the bare exe, for a quick run without installing
        cp "/target/$TARGET/release/$BIN_NAME.exe" /out/unpacked/
        cp "/work/$LOCK_REL" /out/Cargo.lock
        chown -R "$HOST_UID:$HOST_GID" /out'

# keep the resolved dependency versions with the source
if ! cmp -s "$DESKTOP/dist/Cargo.lock" "$PARENT/$LOCK_REL"; then
    cp "$DESKTOP/dist/Cargo.lock" "$PARENT/$LOCK_REL"
fi
rm -f "$DESKTOP/dist/Cargo.lock"

echo "== done"
ls -la "$DESKTOP/dist"

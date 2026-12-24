#!/usr/bin/env bash
# Builds one app's Windows x64 installer, on Linux, in Docker:
#
#   build/scripts/build.sh <app desktop dir> [--rebuild]     e.g. ../myapp/desktop, examples/hello
#   SKIP_STAGE=1 build/scripts/build.sh <dir>                only recompile the shell (reuse app.phar, php-win)
#   STAGE_ONLY=1 build/scripts/build.sh <dir>                only PHP for Windows and app.phar (dev-deploy.sh)
#   PLAIN_SOURCE=1 build/scripts/build.sh <dir>              the app's PHP not encrypted, whatever ENCRYPT_SOURCE in
#                                                            desktop.conf says (dev-deploy.sh)
#   UNSEALED=1 build/scripts/build.sh <dir>                  an empty integrity list: the exe does not check its files
#                                                            (dev-deploy.sh --shell, so app.phar can be swapped)
#   ALLOW_DIRTY=1 build/scripts/build.sh <dir>               build although this repo has uncommitted changes: a sealed
#                                                            build stops on them (clean-tree.sh)
#   TAURI_CONFIG='{"identifier":"…test"}' build.sh <dir>     a test build with its own data folder (Tauri merges it)
#   PUBLISHER="Acme Ltd" COPYRIGHT="…" build.sh <dir>        the publisher for this build (desktop.conf's otherwise)
#   UPDATE_KEY=/path/key build.sh <dir>                      also signs the installer for the app's own updates
#                                                            (ShellConfig::updates): dist/<installer>.exe.sig. The key's
#                                                            password: UPDATE_KEY_PASSWORD_FILE=/path. Stops if it fails
#   APP_BUILD_X=value build.sh <dir>                         any APP_BUILD_* variable reaches the app's crate at compile
#                                                            time (option_env!("APP_BUILD_X")), e.g. a test server's address
#
# The publisher (the installer, the exe's details, the uninstall entry) and the copyright line are the app's, never
# the shell's: PUBLISHER and COPYRIGHT from the environment, else from desktop.conf; a build without a publisher stops.
# COPYRIGHT defaults to "Copyright © <year> <publisher>".
#
#   1. images: noirapi-desktop-tauri (Rust, cargo-xwin, Tauri CLI, NSIS, the gate's tools) and
#      noirapi-desktop-php-win (the official PHP build); --rebuild builds them again
#   2. <dir>/build/php-win (php\ once installed): php8ts.dll, PHP_EXTENSIONS (desktop.conf) with their DLLs, no php.ini
#   3. <dir>/build/app.phar: the app, staged and sealed (stage-app.sh)
#   4. <dir>/build/frontend (the loading page, unless the app has its own) and build/windows/hooks.nsh (the
#      installer hooks: the WebView2 check, php\ cleared on update)
#   5. <dir>/build/noirapi.dll (crates/noirapi-php: the shell's native library, next to the exe once installed; for
#      now the SAPI, linked to php8ts.dll, with the key of the app's encrypted PHP, <dir>/build/source-key, if it asks
#      for that: ENCRYPT_SOURCE), then <dir>/build/integrity: the SHA-256 of app.phar, noirapi.dll and every
#      file in php\, which the app compiles in (ShellConfig::sealed) and checks at every launch before it loads PHP
#   6. cross-compile the app's Tauri crate and bundle the NSIS installer -> <dir>/dist/, with the shell's installer
#      settings (tauri-config.php: per-user install, the hooks, Tauri's WebView2 step off) under the app's own
#
# The app's repo and this one must be siblings (e.g. ~/src/myapp and ~/src/noirapi-desktop): the app's crate depends
# on crates/noirapi-shell by a relative path, which the container keeps.
set -euo pipefail

# shellcheck source=limits.sh
source "$(dirname "${BASH_SOURCE[0]}")/limits.sh"

SHELL_REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
DESKTOP=$(cd "${1:?usage: build.sh <app desktop dir> [--rebuild]}" && pwd)
REBUILD=${2:-}
# shellcheck source=/dev/null
# the environment's publisher wins over desktop.conf's
ENV_PUBLISHER=${PUBLISHER:-}
ENV_COPYRIGHT=${COPYRIGHT:-}
source "$DESKTOP/desktop.conf"
# shellcheck source=extensions.sh
source "$(dirname "${BASH_SOURCE[0]}")/extensions.sh"
# shellcheck source=app-name.sh
source "$(dirname "${BASH_SOURCE[0]}")/app-name.sh"
PHP_EXTENSIONS=$(with_baseline_extensions ${PHP_EXTENSIONS:-})
# the build's test- containers carry the app's name (limits.sh)
LIMITS_PROJECT=${BIN_NAME:-app}
PUBLISHER=${ENV_PUBLISHER:-${PUBLISHER:-}}
COPYRIGHT=${ENV_COPYRIGHT:-${COPYRIGHT:-}}
if [ -z "$PUBLISHER" ] && [ -z "${STAGE_ONLY:-}" ]; then
    echo "no publisher: set PUBLISHER in $DESKTOP/desktop.conf or in the environment (PUBLISHER=\"…\" build.sh …)" >&2
    exit 1
fi
COPYRIGHT=${COPYRIGHT:-"Copyright © $(date +%Y) $PUBLISHER"}
TAURI_IMAGE=noirapi-desktop-tauri:2.13.1-embed
PHP_IMAGE=noirapi-desktop-php-win:8.5.14-ts
STAGE_IMAGE=noirapi-desktop-stage:8.5-20261224
TARGET=x86_64-pc-windows-msvc
HOST_IDS=(-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)")

# shellcheck source=stage-mounts.sh
source "$(dirname "${BASH_SOURCE[0]}")/stage-mounts.sh"
# shellcheck source=clean-tree.sh
source "$(dirname "${BASH_SOURCE[0]}")/clean-tree.sh"
[ -n "${STAGE_ONLY:-}" ] || clean_tree "$SHELL_REPO"

# before the long part: a key that cannot be used
if [ -n "${UPDATE_KEY:-}" ]; then
    [ -z "${UNSEALED:-}" ] || { echo "UPDATE_KEY: an UNSEALED build is not signed as an update" >&2; exit 1; }
    for file in "$UPDATE_KEY" ${UPDATE_KEY_PASSWORD_FILE:+"$UPDATE_KEY_PASSWORD_FILE"}; do
        [ -f "$file" ] && [ -r "$file" ] || { echo "UPDATE_KEY: cannot read $file" >&2; exit 1; }
        if git -C "$(dirname "$file")" rev-parse --is-inside-work-tree > /dev/null 2>&1; then
            echo "UPDATE_KEY: $file is in a git repository: keep the key outside of every one" >&2
            exit 1
        fi
    done
fi

image() { # name dockerfile
    if [ "$REBUILD" = "--rebuild" ] || ! docker image inspect "$1" > /dev/null 2>&1; then
        echo "== docker build $1"
        capped_build -t "$1" -f "$SHELL_REPO/build/docker/$2" "$SHELL_REPO/build/docker"
    fi
}

image "$TAURI_IMAGE" tauri.Dockerfile
image "$PHP_IMAGE" php.Dockerfile
image "$STAGE_IMAGE" stage.Dockerfile

if [ -z "${SKIP_STAGE:-}" ]; then
    echo "== PHP for Windows [${PHP_EXTENSIONS:-}] -> build/php-win"
    rm -rf "$DESKTOP/build/php-win"
    mkdir -p "$DESKTOP/build/php-win"
    capped_run php-win "${HOST_IDS[@]}" -e EXTENSIONS="${PHP_EXTENSIONS:-}" -v "$DESKTOP/build/php-win:/out" "$PHP_IMAGE"
    # an older build's layout (php8ts.dll next to the exe): gone, the exe imports nothing of PHP now
    rm -f "$DESKTOP/build/php8ts.dll"
    # the CA bundle PHP's https calls check servers with (php.net's PHP ships none: curl error 60), checked here and
    # by the integrity list once installed; the shell points curl.cainfo and openssl.cafile at it
    (cd "$SHELL_REPO/build/ca" && sha256sum -c --quiet cacert.pem.sha256)
    cp "$SHELL_REPO/build/ca/cacert.pem" "$DESKTOP/build/php-win/cacert.pem"

    # staging runs the app's PHP, Composer and PRE_STAGE (npm), so it runs in a capped container too: as the host user,
    # with the repos at their host paths. It is other people's code with the network at hand, so it gets no more than
    # it needs (stage-mounts.sh)
    APP_DIR=$(cd "$DESKTOP/${APP_ROOT:?desktop.conf: APP_ROOT}" && pwd)
    stage_mounts "$SHELL_REPO" "$APP_DIR" "$DESKTOP"
    capped_run stage --user "$(id -u):$(id -g)" -e HOME=/tmp/stage-home \
        -e PHP_BIN=php -e COMPOSER_BIN=/usr/local/bin/composer -e PLAIN_SOURCE="${PLAIN_SOURCE:-}" \
        "${STAGE_MOUNTS[@]}" -w "$SHELL_REPO" \
        "$STAGE_IMAGE" "$SHELL_REPO/build/scripts/stage-app.sh" "$DESKTOP"
fi

if [ -n "${STAGE_ONLY:-}" ]; then
    echo "== staged (STAGE_ONLY): $DESKTOP/build/app.phar"
    exit 0
fi

# an app.phar of dev-deploy.sh (plain) must not go into an installer of an app that asks for encryption
if [ "${ENCRYPT_SOURCE:-}" = 1 ] && [ -z "${PLAIN_SOURCE:-}" ] && [ ! -f "$DESKTOP/build/source-key" ]; then
    echo "ENCRYPT_SOURCE: build/app.phar is not encrypted (no build/source-key): build without SKIP_STAGE" >&2
    exit 1
fi

APP_NAME=$(sed -n 's/^ *"productName": *"\([^"]*\)".*/\1/p' "$DESKTOP/src-tauri/tauri.conf.json" | head -1)
rm -rf "$DESKTOP/build/frontend" "$DESKTOP/build/windows"
mkdir -p "$DESKTOP/build/frontend" "$DESKTOP/build/windows"
if [ -f "$DESKTOP/frontend/index.html" ]; then
    cp -a "$DESKTOP/frontend/." "$DESKTOP/build/frontend/"
else
    with_app_name "$APP_NAME" "$SHELL_REPO/build/templates/frontend/index.html" html > "$DESKTOP/build/frontend/index.html"
fi
cp "$SHELL_REPO/build/templates/windows/hooks.nsh" "$DESKTOP/build/windows/hooks.nsh"

if [ ! -f "$DESKTOP/src-tauri/icons/icon.ico" ]; then
    echo "== icons from assets/icon-source.png"
    capped_run icons "${HOST_IDS[@]}" -v "$DESKTOP:/src" "$TAURI_IMAGE" sh -c '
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
COPY=("$SHELL_REL/Cargo.toml" "$SHELL_REL/Cargo.lock" "$SHELL_REL/rustfmt.toml" "$SHELL_REL/clippy.toml" "$SHELL_REL/crates"
    "$SHELL_REL/build/scripts/tauri-config.php")
case "$DESKTOP" in
    "$SHELL_REPO"/*)
        LOCK_REL="$SHELL_REL/Cargo.lock"
        COPY+=("$SHELL_REL/examples")
        ;;
    *)
        LOCK_REL="$APP_REL/src-tauri/Cargo.lock"
        COPY+=("$APP_REL/src-tauri" "$APP_REL/build/frontend" "$APP_REL/build/windows" "$APP_REL/build/build-id"
            "$APP_REL/build/php-win" "$APP_REL/build/app.phar")
        # the shell workspace builds noirapi.dll, and cargo loads every member's manifest: the examples' crates
        for member in "$SHELL_REPO"/examples/*/src-tauri; do
            COPY+=("${member#"$PARENT"/}")
        done
        ;;
esac

# the two repos and nothing beside them: every crate's build script runs in there, with the network
SOURCES=(-v "$SHELL_REPO:/src/$SHELL_REL:ro")
case "$DESKTOP" in "$SHELL_REPO"/*) ;; *) SOURCES+=(-v "$DESKTOP:/src/$APP_REL:ro") ;; esac

# APP_BUILD_*: values the app's crate reads at compile time (option_env!), handed into the container by name
APP_BUILD_ENV=()
while IFS='=' read -r name _; do
    case "$name" in APP_BUILD_*) APP_BUILD_ENV+=(-e "$name") ;; esac
done < <(env)
[ ${#APP_BUILD_ENV[@]} -eq 0 ] || echo "== app build settings: ${APP_BUILD_ENV[*]}"

echo "== cross-compile $BIN_NAME for $TARGET and bundle NSIS"
mkdir -p "$DESKTOP/dist"
# sources are copied into the container (Tauri writes src-tauri/gen/ while building); cargo's registry, the MSVC/SDK
# download of cargo-xwin and the target dir stay in named volumes between builds
capped_run build-windows "${HOST_IDS[@]}" \
    -e TARGET="$TARGET" -e SHELL_REL="$SHELL_REL" -e APP_REL="$APP_REL" -e LOCK_REL="$LOCK_REL" -e BIN_NAME="$BIN_NAME" \
    -e COPY="${COPY[*]}" -e UNSEALED="${UNSEALED:-}" \
    -e PUBLISHER="$PUBLISHER" -e COPYRIGHT="$COPYRIGHT" -e USER_TAURI_CONFIG="${TAURI_CONFIG:-}" "${APP_BUILD_ENV[@]}" \
    "${SOURCES[@]}" \
    -v "$DESKTOP/dist:/out" \
    -v noirapi-desktop-cargo-registry:/usr/local/cargo/registry \
    -v noirapi-desktop-xwin-cache:/xwin-cache \
    -v noirapi-desktop-target:/target \
    "$TAURI_IMAGE" sh -euc '
        # one build at a time on the shared target volume: the build of another app would delete the bundle/ of this
        # one while makensis runs, or leave its exe, installer or noirapi.dll where this one copies from. Held until
        # the container ends (fd 9), released by the kernel even when a step fails.
        exec 9> /target/.build.lock
        if ! flock -n 9; then
            echo "== another app is being built on the shared target volume: waiting for it"
            flock 9
        fi
        mkdir -p /work
        cd /src
        # $COPY: paths without spaces, split on purpose
        tar -cf - --exclude=target --exclude=gen --exclude=dist --exclude="build/app" $COPY | tar -xf - -C /work

        # noirapi.dll: built with the shell workspace (its lock); installed next to the exe (bundle.resources)
        # with the key of the encrypted PHP of this app.phar, or none
        key=
        [ ! -f "/src/$APP_REL/build/source-key" ] || key=$(cat "/src/$APP_REL/build/source-key")
        (cd "/work/$SHELL_REL" && NOIRAPI_SOURCE_KEY=$key cargo xwin build --release --locked --target "$TARGET" -p noirapi-php)
        cp "/target/$TARGET/release/noirapi.dll" "/work/$APP_REL/build/noirapi.dll"
        rm -f "/work/$APP_REL/build/php-win/noirapi.dll" # an earlier layout
        # the list the exe checks at launch, with the paths as installed (php-win is php\)
        cd "/work/$APP_REL/build"
        if [ -n "$UNSEALED" ]; then
            echo "== UNSEALED: the exe will not check its files"
            : > integrity
        else
            { sha256sum app.phar noirapi.dll; find php-win -type f | LC_ALL=C sort | xargs sha256sum | sed "s#  php-win/#  php/#"; } > integrity
            echo "== integrity: $(wc -l < integrity) files"
        fi

        cd "/work/$APP_REL/src-tauri"
        # the target volume is shared by every app: drop the bundles of earlier builds, so /out gets only this one
        rm -rf "/target/$TARGET/release/bundle"
        # the installer settings of the shell (where the app sets none), the publisher and copyright, under a
        # TAURI_CONFIG given by the caller (it wins). No apostrophes in here: this script is in single quotes
        TAURI_CONFIG=$(php "/work/$SHELL_REL/build/scripts/tauri-config.php" tauri.conf.json)
        echo "== tauri config: $TAURI_CONFIG"
        echo "== publisher: $PUBLISHER ($COPYRIGHT)"
        # --config, not the TAURI_CONFIG variable: the bundler (the installer) reads only the flag; the CLI hands it on
        # to the exe build as TAURI_CONFIG
        cargo tauri build --runner cargo-xwin --target "$TARGET" --bundles nsis --config "$TAURI_CONFIG"
        rm -rf /out/unpacked && mkdir -p /out/unpacked
        cp /target/$TARGET/release/bundle/nsis/*.exe /out/
        # the installer of this build, among earlier ones in dist/
        (cd "/target/$TARGET/release/bundle/nsis" && ls -- *.exe) > /out/unpacked/installer
        # the bare exe, for a quick run without installing
        cp "/target/$TARGET/release/$BIN_NAME.exe" /out/unpacked/
        # back to <dir>/build (below): php\ as the installer has it, and the list the exe was built with
        cp "/work/$APP_REL/build/noirapi.dll" "/work/$APP_REL/build/integrity" /out/unpacked/
        cp "/work/$LOCK_REL" /out/Cargo.lock
        chown -R "$HOST_UID:$HOST_GID" /out'

# keep the resolved dependency versions with the source
if ! cmp -s "$DESKTOP/dist/Cargo.lock" "$PARENT/$LOCK_REL"; then
    # said aloud: a version that came in here was looked at by nobody yet
    locked() { awk '/^name = /{ name = $3 } /^version = /{ print name, $3 }' "$1" | tr -d '"' | LC_ALL=C sort; }
    echo "== $LOCK_REL changed: look at it before you commit it (< before, > this build)"
    diff <(locked "$PARENT/$LOCK_REL") <(locked "$DESKTOP/dist/Cargo.lock") | grep '^[<>]' || true
    cp "$DESKTOP/dist/Cargo.lock" "$PARENT/$LOCK_REL"
fi
rm -f "$DESKTOP/dist/Cargo.lock"
cp "$DESKTOP/dist/unpacked/noirapi.dll" "$DESKTOP/build/noirapi.dll"
rm -f "$DESKTOP/build/php-win/noirapi.dll"
mv "$DESKTOP/dist/unpacked/integrity" "$DESKTOP/build/integrity"

INSTALLER=$(cat "$DESKTOP/dist/unpacked/installer")
rm -f "$DESKTOP/dist/unpacked/installer" "$DESKTOP/dist/$INSTALLER.sig"

# the signature an installed app checks its update with. Not in the build's container: that one runs the build scripts
# of every crate, and has the network. This one has the key, the installer and nothing else.
if [ -n "${UPDATE_KEY:-}" ]; then
    # <productName>_<version>_x64-setup.exe: the version goes into the signature
    VERSION=${INSTALLER%_x64-setup.exe}
    VERSION=${VERSION##*_}
    echo "== signing $INSTALLER for version $VERSION"
    SIGN_MOUNTS=(-v "$(realpath "$UPDATE_KEY"):/run/update.key:ro")
    [ -z "${UPDATE_KEY_PASSWORD_FILE:-}" ] \
        || SIGN_MOUNTS+=(-v "$(realpath "$UPDATE_KEY_PASSWORD_FILE"):/run/update.password:ro")
    capped_run sign --user "$(id -u):$(id -g)" --network none -e HOME=/tmp \
        -e VERSION="$VERSION" -e INSTALLER="$INSTALLER" "${SIGN_MOUNTS[@]}" -v "$DESKTOP/dist:/out" -w /tmp \
        "$TAURI_IMAGE" sh -euc '
            password=
            [ ! -f /run/update.password ] || password=$(cat /run/update.password)
            TAURI_SIGNING_PRIVATE_KEY_PASSWORD=$password cargo tauri signer sign \
                -f /run/update.key --app-version "$VERSION" "/out/$INSTALLER" > /dev/null'
    [ -s "$DESKTOP/dist/$INSTALLER.sig" ] || { echo "no signature was written" >&2; exit 1; }
fi

echo "== done"
ls -la "$DESKTOP/dist"

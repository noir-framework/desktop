#!/usr/bin/env bash
# The Rust quality gate of the shell, in Docker (noirapi-desktop-tauri). Run once before every commit:
#
#   build/scripts/gate.sh             fmt, clippy (Linux and the Windows target), tests, deny, machete
#   build/scripts/gate.sh --outdated  also cargo outdated (when Cargo.toml / Cargo.lock change)
#
# | PHP tool            | here                                                                       |
# | php-cs-fixer, phpcs | cargo fmt --check (rustfmt.toml)                                           |
# | PHPStan, Psalm      | the compiler + clippy pedantic, -D warnings, for Linux and Windows (cfg(windows)) |
# | PHPUnit             | cargo test (noirapi-shell-php's tests run real PHP: Debian's libphp)       |
# | composer audit      | cargo deny check (advisories, licences, bans, sources: deny.toml)          |
# | unused dependencies | cargo machete                                                              |
# | build scripts       | tauri-config-test.php (whose installer settings win), app-name-test.sh,    |
# |                     | clean-tree-test.sh, stage-mounts-test.sh (what staging sees of this PC),   |
# |                     | staged-leaks-test.sh (what an app.phar may not take along), trim-test.sh,  |
# |                     | encrypt-source-test.sh                                                     |
# | supply chain        | pins-test.sh: actions and images pinned by their content                   |
#
# The source is copied into the container, so nothing is written to the repo. The example app needs what its build
# would make (a build id, the loading page, icons); placeholders stand in for those, and its bundle resources (PHP,
# app.phar) are switched off through TAURI_CONFIG, as clippy and the tests do not bundle.
set -euo pipefail

# shellcheck source=limits.sh
source "$(dirname "${BASH_SOURCE[0]}")/limits.sh"

SHELL_REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
TAURI_IMAGE=noirapi-desktop-tauri:2.13.1-embed
OUTDATED=${1:-}

if ! docker image inspect "$TAURI_IMAGE" > /dev/null 2>&1; then
    capped_build -t "$TAURI_IMAGE" -f "$SHELL_REPO/build/docker/tauri.Dockerfile" "$SHELL_REPO/build/docker"
fi

capped_run gate \
    -e OUTDATED="$OUTDATED" \
    -e TAURI_CONFIG='{"bundle":{"resources":null}}' \
    -v "$SHELL_REPO:/src:ro" \
    -v noirapi-desktop-cargo-registry:/usr/local/cargo/registry \
    -v noirapi-desktop-xwin-cache:/xwin-cache \
    -v noirapi-desktop-gate-target:/target \
    -v noirapi-desktop-advisory-db:/root/.cargo/advisory-dbs \
    "$TAURI_IMAGE" bash -euc '
        mkdir -p /work/shell
        cd /src
        tar -cf - --exclude=./target --exclude=gen --exclude=dist --exclude=.git --exclude=./node_modules . | tar -xf - -C /work/shell
        cd /work/shell
        for app in examples/*/; do
            mkdir -p "$app/build/frontend"
            [ -f "$app/build/build-id" ] || echo gate > "$app/build/build-id"
            [ -f "$app/build/integrity" ] || : > "$app/build/integrity"
            [ -f "$app/build/frontend/index.html" ] || cp build/templates/frontend/index.html "$app/build/frontend/"
            [ -f "$app/src-tauri/icons/icon.ico" ] || (cd "$app/src-tauri" && cargo tauri icon ../assets/icon-source.png -o icons > /dev/null 2>&1)
        done

        step() { echo; echo "== $*"; "$@"; }
        step cargo fmt --all --check
        step cargo clippy --workspace --all-targets --locked -- -D warnings
        step cargo xwin clippy --workspace --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
        # libnoirapi.so for the embedded-PHP tests (tests/embed.rs loads it as the shell loads noirapi.dll)
        step cargo build -p noirapi-php --locked
        step cargo test --workspace --locked
        # once more with a key in the library (the workspace run above had none): an app.phar with encrypted PHP
        key=000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
        step env NOIRAPI_SOURCE_KEY=$key cargo build -p noirapi-php --locked
        step env NOIRAPI_SOURCE_KEY=$key cargo test -p noirapi-shell-php --locked --test encrypted
        step cargo build -p noirapi-php --locked
        step php build/scripts/tauri-config-test.php
        step bash build/scripts/app-name-test.sh
        step bash build/scripts/clean-tree-test.sh
        step bash build/scripts/stage-mounts-test.sh
        step bash build/scripts/staged-leaks-test.sh
        step bash build/scripts/trim-test.sh
        step bash build/scripts/encrypt-source-test.sh
        step bash build/scripts/pins-test.sh
        step cargo deny --locked check
        step cargo machete
        if [ "$OUTDATED" = "--outdated" ]; then
            step cargo outdated --workspace --root-deps-only
        fi
        echo; echo "== gate: all green"'

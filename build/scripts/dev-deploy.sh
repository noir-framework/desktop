#!/usr/bin/env bash
# The dev loop for an app installed on this PC's Windows, from WSL, without the installer: rebuilds app.phar, closes
# the running app, swaps the files in its per-user install folder (%LOCALAPPDATA%\<productName>\) and starts it again.
# Its data folder (%LOCALAPPDATA%\<identifier>\) is not touched.
#
#   build/scripts/dev-deploy.sh <app desktop dir>             PHP, templates, CSS, JS: only app.phar
#   build/scripts/dev-deploy.sh <app desktop dir> --shell     the shell changed too: build.sh, then the exe and php\
#                                                             (UNSEALED: that exe does not check its files, so the
#                                                             plain mode can swap app.phar under it)
#   build/scripts/dev-deploy.sh <app desktop dir> --no-build  deploy what <dir>/build and <dir>/dist hold
#
# The app must have been installed once with its installer (that makes the folder, the shortcuts and the
# uninstaller). DEV_INSTALL_DIR overrides the install folder. An installer's exe checks its files (build.sh,
# integrity): after the plain mode it refuses the new app.phar, so run --shell once first.
# The app's PHP stays plain here, whatever ENCRYPT_SOURCE says: the installed noirapi.dll has another build's key.
#
# The exe and product names come from the app's desktop.conf (BIN_NAME) and tauri.conf.json (productName).
set -euo pipefail

SHELL_REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
DESKTOP=$(cd "${1:?usage: dev-deploy.sh <app desktop dir> [--shell|--no-build]}" && pwd)
MODE=${2:-}
# shellcheck source=/dev/null
source "$DESKTOP/desktop.conf"
EXE="$BIN_NAME.exe"
PRODUCT=$(sed -n 's/^ *"productName": *"\([^"]*\)".*/\1/p' "$DESKTOP/src-tauri/tauri.conf.json" | head -1)
[ -n "$PRODUCT" ] || { echo "no productName in $DESKTOP/src-tauri/tauri.conf.json" >&2; exit 1; }

command -v cmd.exe > /dev/null || { echo "run this from WSL" >&2; exit 1; }
LOCALAPPDATA_WIN=$(cmd.exe /c 'echo %LOCALAPPDATA%' 2> /dev/null | tr -d '\r')
INSTALL=${DEV_INSTALL_DIR:-"$(wslpath "$LOCALAPPDATA_WIN")/$PRODUCT"}
[ -f "$INSTALL/$EXE" ] || { echo "no installed app in $INSTALL: run its installer once" >&2; exit 1; }

case "$MODE" in
    --shell) PLAIN_SOURCE=1 UNSEALED=1 "$SHELL_REPO/build/scripts/build.sh" "$DESKTOP" ;;
    --no-build) ;;
    "") PLAIN_SOURCE=1 STAGE_ONLY=1 "$SHELL_REPO/build/scripts/build.sh" "$DESKTOP" ;;
    *) echo "unknown option $MODE" >&2; exit 2 ;;
esac

# the PIDs of the app's exe: processes are closed by PID, never by image name
pids() { tasklist.exe /FI "IMAGENAME eq $EXE" /FO CSV /NH 2> /dev/null | tr -d '\r' | awk -F'","' 'NF > 1 { print $2 }'; }
running() { [ -n "$(pids)" ]; }
close() { # [/F]
    for pid in $(pids); do taskkill.exe /PID "$pid" "$@" > /dev/null 2>&1 || true; done
    for _ in $(seq 1 20); do running || break; sleep 0.25; done
}

if running; then
    echo "== closing $EXE (PIDs: $(pids | tr '\n' ' '))"
    # a normal close first (the shell ends PHP through its Job Object), then force it: the normal one sometimes
    # leaves the exe running
    close
    running && close /F
    running && { echo "$EXE does not close" >&2; exit 1; }
    sleep 0.5 # PHP leaves with the shell; give Windows a moment to release app.phar
fi

echo "== replacing files in $INSTALL"
cp "$DESKTOP/build/app.phar" "$INSTALL/app.phar"
if [ "$MODE" = "--shell" ]; then
    cp "$DESKTOP/dist/unpacked/$EXE" "$INSTALL/$EXE"
    rm -f "$INSTALL/php8ts.dll" # an earlier layout
    cp "$DESKTOP/build/noirapi.dll" "$INSTALL/noirapi.dll"
    rm -rf "$INSTALL/php" && cp -r "$DESKTOP/build/php-win" "$INSTALL/php"
fi

echo "== starting $PRODUCT"
powershell.exe -NoProfile -Command "Start-Process -FilePath '$(wslpath -w "$INSTALL/$EXE")'" > /dev/null
echo "== done (build $(cat "$DESKTOP/build/build-id"))"

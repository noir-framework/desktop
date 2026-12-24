#!/usr/bin/env bash
# The build's check for what must not leave this PC with the app: everything staged goes into app.phar, a plain archive
# that anybody who has the installer can read.
#
#   build/scripts/staged-leaks.sh <staged app dir> <path>...
#
# Refused, each file by its name (never the text that was found):
#
# - a file with one of the <path>s in it (stage-app.sh gives the folders of this build): the developer's user name and
#   projects;
# - a private key or a service's API token, outside vendor/ (libraries carry keys for their own tests);
# - a file that is there by mistake: .env, a .git folder, a config of a server or of development.
#
# Tests: staged-leaks-test.sh.
#
# 2026-12-24: created. Compiled templates named the build's folder, and a server's example config was in an archive.
set -euo pipefail

APP=$(cd "${1:?usage: staged-leaks.sh <staged app dir> <path>...}" && pwd)
shift
found=0
refuse() { # <why>, the files on stdin
    local file
    while IFS= read -r file; do
        [ -n "$file" ] || continue
        echo "staged-leaks: ${file#"$APP"/}: $1" >&2
        found=1
    done
}

for path in "$@"; do
    # "/" and the like are in every file
    [ "${#path}" -ge 5 ] || continue
    refuse "names a folder of this PC" < <(grep -rlF -- "$path" "$APP" || true)
done

KEYS='-----BEGIN [A-Z ]*PRIVATE KEY|sk_live_[0-9A-Za-z]{16}|rk_live_[0-9A-Za-z]{16}|sk-ant-[0-9A-Za-z_-]{20}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35}|gh[pousr]_[0-9A-Za-z]{36}|github_pat_[0-9A-Za-z_]{40}|xox[abprs]-[0-9A-Za-z-]{20}'
refuse "holds a private key or an API token" < <(grep -rlE --exclude-dir=vendor -e "$KEYS" "$APP" || true)

refuse "is not for the installed app" < <(
    find "$APP" -path "$APP/vendor" -prune -o \( -name .git -o -name '.env' -o -name '.env.*' \) -print
    find "$APP" -path "$APP/app/config/*" \( -name '*.neon.*' -o -name '*.neon~' \) -print
)

[ "$found" = 0 ] || { echo "staged-leaks: leave these out of STAGE_PATHS, or remove them in POST_STAGE" >&2; exit 1; }

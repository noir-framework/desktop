#!/usr/bin/env bash
# Sourced by build.sh: what the staging container sees of this PC (tests: stage-mounts-test.sh).
#
# Staging runs the app's npm and Composer packages with the network at hand. One bad release of one of them could send
# off whatever it can read, and it once saw the folder with every project in it. Now:
#
# - the shell's repo, read-only; the app's repo, writable (PRE_STAGE builds into it), and its desktop dir;
# - Composer path repositories of the app (composer.json), read-only;
# - the app's .git read-only: a hook or an alias written there would run on the PC with the next git command. A
#   worktree's repository, elsewhere, read-only too (stage-app.sh reads the commit for the build id);
# - app/config/*.neon, the development configs with their passwords, empty: they are never staged (stage-app.sh).
#
#   stage_mounts <shell repo> <app dir> <desktop dir>    sets STAGE_MOUNTS, arguments for docker run
stage_mounts() {
    local shell=$1 app=$2 desktop=$3 url path common config
    STAGE_MOUNTS=(-v "$shell:$shell:ro" -v "$app:$app" -v "$desktop:$desktop")

    if [ -f "$app/composer.json" ]; then
        while IFS= read -r url; do
            path=$(cd "$app" && cd "$url" 2> /dev/null && pwd) || continue
            # one that holds the app itself (a folder of projects) is refused, not mounted
            case "$app/" in "$path"/*) echo "composer.json: the path repository $url holds the app" >&2; return 1 ;; esac
            STAGE_MOUNTS+=(-v "$path:$path:ro")
        done < <(grep -oE '"url"[[:space:]]*:[[:space:]]*"\.{0,2}/[^"]*"' "$app/composer.json" | sed 's/.*"\([^"]*\)"$/\1/; s#\\/#/#g' | sort -u)
    fi

    if [ -e "$app/.git" ]; then
        STAGE_MOUNTS+=(-v "$app/.git:$app/.git:ro")
        common=$(git -C "$app" rev-parse --path-format=absolute --git-common-dir 2> /dev/null || true)
        case "${common:-$app/}" in "$app"/*) ;; *) STAGE_MOUNTS+=(-v "$common:$common:ro") ;; esac
    fi

    for config in "$app"/app/config/*.neon; do
        [ ! -f "$config" ] || STAGE_MOUNTS+=(-v "/dev/null:$config:ro")
    done
}

#!/usr/bin/env bash
# Tests clean-tree.sh (gate.sh runs them): which trees a sealed build takes.
set -euo pipefail
# shellcheck source=clean-tree.sh
source "$(dirname "${BASH_SOURCE[0]}")/clean-tree.sh"
unset UNSEALED ALLOW_DIRTY

repo=$(mktemp -d)
trap 'rm -rf "$repo"' EXIT
takes() { # what it is; the environment comes before the call
    clean_tree "$repo" > /dev/null 2>&1 || { echo "clean-tree: refused $1" >&2; exit 1; }
}
refuses() {
    ! (clean_tree "$repo") > /dev/null 2>&1 || { echo "clean-tree: took $1" >&2; exit 1; }
}
takes 'a folder that is no repository'
git -C "$repo" init -q
echo out > "$repo/.gitignore"
echo 1 > "$repo/a"
git -C "$repo" add -A
git -C "$repo" -c user.name=test -c user.email=test@example.com -c core.hooksPath=/dev/null commit -q -m test
takes 'a clean tree'
echo x > "$repo/out"
takes 'ignored files (what a build writes)'
echo 2 > "$repo/a"
refuses 'a changed file'
ALLOW_DIRTY=1 takes 'a changed file with ALLOW_DIRTY'
UNSEALED=1 takes 'a changed file in an UNSEALED build'
git -C "$repo" checkout -q a
echo new > "$repo/b"
refuses 'a new file'
echo 'clean-tree: ok'

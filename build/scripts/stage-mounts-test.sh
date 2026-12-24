#!/usr/bin/env bash
# Tests stage-mounts.sh (gate.sh runs them): what the staging container sees.
set -euo pipefail
# shellcheck source=stage-mounts.sh
source "$(dirname "${BASH_SOURCE[0]}")/stage-mounts.sh"

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
fail() { echo "stage-mounts: $1" >&2; exit 1; }
has() { printf '%s\n' "${STAGE_MOUNTS[@]}" | grep -qxF -- "$1" || fail "no $1"; }
hasnt() { ! printf '%s\n' "${STAGE_MOUNTS[@]}" | grep -qE -- "$1" || fail "has $1"; }

mkdir -p "$root/shell" "$root/app/desktop" "$root/app/app/config" "$root/library" "$root/other"
echo 'password: x' > "$root/app/app/config/dev.neon"
echo '{"repositories": [{"type": "path", "url": "../library"}, {"type": "vcs", "url": "https://example.com/x"}]}' \
    > "$root/app/composer.json"
git -C "$root/app" init -q
stage_mounts "$root/shell" "$root/app" "$root/app/desktop"
has "$root/shell:$root/shell:ro"
has "$root/app:$root/app"
has "$root/library:$root/library:ro"
has "$root/app/.git:$root/app/.git:ro"
has "/dev/null:$root/app/app/config/dev.neon:ro"
hasnt "^$root:"
hasnt "$root/other"
hasnt example.com

echo '{"repositories": [{"type": "path", "url": "../"}]}' > "$root/app/composer.json"
! (stage_mounts "$root/shell" "$root/app" "$root/app/desktop") 2> /dev/null || fail 'took the folder of every project'
rm "$root/app/composer.json"

git -C "$root/app" -c user.name=test -c user.email=test@example.com -c core.hooksPath=/dev/null \
    commit -q --allow-empty -m test
git -C "$root/app" worktree add -q "$root/tree"
stage_mounts "$root/shell" "$root/tree" "$root/tree/desktop"
has "$root/app/.git:$root/app/.git:ro"
echo "stage-mounts: ok"

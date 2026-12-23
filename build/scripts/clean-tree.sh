# shellcheck shell=bash
# Sourced by the build scripts. The builds copy the shell's working tree, not a commit, so an installer made while
# someone works on the shell would carry unfinished code, sealed as if it were meant. (2026-12-23: an app's release
# build did; it showed only in the app's Cargo.lock.)

# clean_tree <shell repo>: stops the build when the tree has changes that are not committed, new files too, and says
# which commit goes in. Not for an UNSEALED build (the dev loop); ALLOW_DIRTY=1 builds anyway. A copy that is no git
# repository (an unpacked archive) has nothing to compare with.
clean_tree() {
    local repo=$1 changes commit
    [ -z "${UNSEALED:-}" ] || return 0
    if ! commit=$(git -C "$repo" rev-parse --short HEAD 2> /dev/null); then
        return 0
    fi
    changes=$(git -C "$repo" status --porcelain)
    if [ -z "$changes" ]; then
        echo "== the shell: commit $commit"
    elif [ -n "${ALLOW_DIRTY:-}" ]; then
        echo "== the shell: commit $commit with uncommitted changes (ALLOW_DIRTY)"
    else
        {
            echo "the shell has uncommitted changes, which would go into this build:"
            echo "$changes"
            echo "Commit them, build from a clean clone, or set ALLOW_DIRTY=1 (UNSEALED=1 for a dev build)."
        } >&2
        return 1
    fi
}

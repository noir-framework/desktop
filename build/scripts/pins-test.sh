#!/usr/bin/env bash
# What the builds and CI fetch by name is pinned by its content (gate.sh runs this): a tag can be moved to other code by
# whoever holds the account, a commit's or an image's SHA cannot. How to move a pin: CONTRIBUTING.md, "Pins".
#
# - an action in .github/workflows: its commit, the version as a comment;
# - a Docker image, in a Dockerfile's FROM or in a workflow's docker run: @sha256 (our own noirapi-desktop-* are built
#   here).
set -euo pipefail
cd "${1:-$(dirname "${BASH_SOURCE[0]}")/../..}"
bad=$(
    grep -rnE '^\s*(- )?uses:' .github/workflows | grep -vE 'uses: [A-Za-z0-9_./-]+@[0-9a-f]{40} # v[0-9]' || true
    grep -nE '^FROM ' build/docker/*.Dockerfile | grep -vE '@sha256:[0-9a-f]{64}( |$)|FROM \$\{PHP_IMAGE\}' || true
    grep -rnE '(^|[ "])([a-z0-9.-]+/)*(php|node|rust|debian|composer|gitleaks):[a-z0-9][a-z0-9.-]*' .github/workflows \
        | grep -vE ':[0-9]+:\s*#|@sha256:[0-9a-f]{64}' || true
)
if [ -n "$bad" ]; then
    printf 'pins: not pinned by content:\n%s\n' "$bad" >&2
    exit 1
fi
echo "pins: ok"

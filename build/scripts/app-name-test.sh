#!/usr/bin/env bash
# Tests app-name.sh (gate.sh runs them): any name comes out as it is, or as HTML.
set -euo pipefail
# shellcheck source=app-name.sh
source "$(dirname "${BASH_SOURCE[0]}")/app-name.sh"

template=$(mktemp)
trap 'rm -f "$template"' EXIT
echo '<title>{{APP_NAME}}</title> {{APP_NAME}}' > "$template"
same() { # expected actual
    [ "$1" = "$2" ] || { echo "app-name: expected '$1', got '$2'" >&2; exit 1; }
}
same '<title>Example</title> Example' "$(with_app_name Example "$template")"
same '<title>Smith & Co</title> Smith & Co' "$(with_app_name 'Smith & Co' "$template")"
same '<title>Smith &amp; Co</title> Smith &amp; Co' "$(with_app_name 'Smith & Co' "$template" html)"
same '<title>a/b\1 &lt;c&gt;</title> a/b\1 &lt;c&gt;' "$(with_app_name 'a/b\1 <c>' "$template" html)"
echo 'app-name: ok'

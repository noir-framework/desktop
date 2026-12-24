#!/usr/bin/env bash
# Tests of staged-leaks.sh, with an app made here.
set -euo pipefail

CHECK="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/staged-leaks.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/app"
fail() { echo "staged-leaks: $1" >&2; exit 1; }

fresh() {
    rm -rf "$app"
    mkdir -p "$app/app/config" "$app/vendor/lib/tests" "$app/htdocs"
    echo 'dev: false' > "$app/app/config/hello.desktop.neon"
    echo "<?php // see /home/somebody/docs" > "$app/htdocs/index.php"
    printf -- '-----BEGIN %s KEY-----\n' PRIVATE > "$app/vendor/lib/tests/key.pem"
}
refused() { # <file that must be named>, <what>
    if out=$(bash "$CHECK" "$app" /work/projects/hello 2>&1); then fail "$2 passed"; fi
    grep -qF "staged-leaks: $1: " <<< "$out" || fail "$2: the file is not named: $out"
}

fresh
bash "$CHECK" "$app" /work/projects/hello / || fail "a clean app was refused"

echo '/** source: /work/projects/hello/app/x.latte */' > "$app/htdocs/t.php"
refused htdocs/t.php "a folder of this PC"

fresh; printf 'x\0/work/projects/hello/x' > "$app/htdocs/a.bin"
refused htdocs/a.bin "a folder of this PC in a binary file"

fresh; mkdir -p "$app/vendor/own"; echo '/work/projects/hello' > "$app/vendor/own/a.php"
refused vendor/own/a.php "a folder of this PC in vendor/"

fresh; printf -- '-----BEGIN RSA %s KEY-----\nabc\n' PRIVATE > "$app/app/a.pem"
refused app/a.pem "a private key"
if grep -q abc <<< "$out"; then fail "the key is shown"; fi

fresh; printf 'key: %s_live_%s\n' sk 0123456789abcdef0123 > "$app/app/config/hello.desktop.neon"
refused app/config/hello.desktop.neon "an API token"

fresh; touch "$app/app/config/example.com.neon.example"
refused app/config/example.com.neon.example "a server's example config"

fresh; touch "$app/.env"
refused .env "an .env file"

echo "staged-leaks: ok"

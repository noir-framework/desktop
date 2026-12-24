#!/usr/bin/env bash
# Tests of encrypt-source.php (php on the PATH): which files it takes, and that they are what it says.
set -euo pipefail

ENCRYPT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/encrypt-source.php"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/app"
fail() { echo "encrypt-source: $1" >&2; exit 1; }

mkdir -p "$app"/{app/lib,htdocs,prebuilt/latte,vendor/acme/lib}
for f in app/lib/A.php app/lib/B.PHP prebuilt/latte/t.php htdocs/index.php htdocs/router.php vendor/acme/lib/V.php htdocs/a.js app/x.latte; do
    echo "<?php // readable $f" > "$app/$f"
done
touch "$app/app/empty.php"
cp -a "$app" "$work/plain"

php "$ENCRYPT" "$app" "$work/key" > /dev/null || fail "failed"
[ "$(cd "$app" && grep -rl readable . | LC_ALL=C sort | tr '\n' ' ')" = "./app/x.latte ./htdocs/a.js ./htdocs/router.php ./vendor/acme/lib/V.php " ] \
    || fail "not the files it should take: $(cd "$app" && grep -rl readable .)"
grep -qE '^[0-9a-f]{64}$' "$work/key" || fail "the key is not 64 hex digits"
[ "$(stat -c %a "$work/key")" = 600 ] || fail "others may read the key"
for f in app/lib/A.php app/lib/B.PHP app/empty.php prebuilt/latte/t.php htdocs/index.php; do
    php -r '
        [, $file, $plain, $key] = $argv;
        $bytes = file_get_contents($file);
        $code = openssl_decrypt(substr($bytes, 20), "chacha20", hex2bin(trim(file_get_contents($key))), OPENSSL_RAW_DATA, "\0\0\0\0" . substr($bytes, 8, 12));
        exit(substr($bytes, 0, 8) === "NSPENC1\n" && $code === "NSPENC1\n" . file_get_contents($plain) ? 0 : 1);
    ' "$app/$f" "$work/plain/$f" "$work/key" || fail "$f does not decrypt"
done

if php "$ENCRYPT" "$app" "$work/key2" > /dev/null 2>&1; then fail "encrypted twice"; fi
[ ! -e "$work/key2" ] || fail "a key of a run that failed"
php "$ENCRYPT" "$work/plain" "$work/key2" > /dev/null
if cmp -s "$work/key" "$work/key2"; then fail "the same key for two builds"; fi

echo "encrypt-source: ok"

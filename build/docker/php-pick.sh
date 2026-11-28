#!/bin/sh
# Copies php8ts.dll (php\ once installed, next to noirapi.dll) and the extensions in $EXTENSIONS (with the DLLs each
# one loads) from the official build (/opt/php-full) to /out, then hands the files to HOST_UID:HOST_GID. See
# php.Dockerfile.
set -eu

FULL=/opt/php-full
OUT=/out
mkdir -p "$OUT/ext"
cp "$FULL/php8ts.dll" "$FULL/license.txt" "$OUT/"

# the DLLs next to php8ts.dll that an extension needs, with theirs (8.5.13 x64, read with `objdump -p` on
# 2026-11-27 for NTS, the same for TS on 2026-11-28); mbstring, gd, fileinfo, zip, exif, xsl, pdo_mysql need none. Check again on a PHP bump.
libs_of() {
    case "$1" in
        pdo_sqlite | sqlite3) echo libsqlite3.dll ;;
        openssl) echo libcrypto-3-x64.dll libssl-3-x64.dll ;;
        curl) echo libssh2.dll nghttp2.dll brotlidec.dll brotlicommon.dll libcrypto-3-x64.dll libssl-3-x64.dll ;;
        sodium) echo libsodium.dll ;;
        intl) echo icuin77.dll icuio77.dll icuuc77.dll icudt77.dll ;;
        *) ;;
    esac
}

for e in ${EXTENSIONS:-}; do
    if [ ! -f "$FULL/ext/php_$e.dll" ]; then
        echo "php-pick: no extension $e in the official build (ext/php_$e.dll)" >&2
        exit 1
    fi
    cp "$FULL/ext/php_$e.dll" "$OUT/ext/"
    for lib in $(libs_of "$e"); do
        cp "$FULL/$lib" "$OUT/"
    done
done

chown -R "${HOST_UID:-0}:${HOST_GID:-0}" "$OUT"
echo "php-pick: php8ts.dll + [${EXTENSIONS:-}] -> $OUT"

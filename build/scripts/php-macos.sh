#!/usr/bin/env bash
# Compiles the pinned official PHP release on a Mac: thread-safe, with the embed SAPI as a shared library (libphp),
# the same version, checksum and extensions as Linux (build/docker/php-linux.Dockerfile: bump both together).
#
#   build/scripts/php-macos.sh <prefix>        e.g. ~/php-zts; then PHP_CONFIG=<prefix>/bin/php-config cargo build
#   build/scripts/php-macos.sh --deps          only the Homebrew libraries (a PHP built before links them)
#
# The libraries come from Homebrew (installed here if missing), so this PHP is for building and testing on this Mac
# (CI: .github/workflows/macos.yml), not yet for shipping: an app's copy will need its libraries next to it and its
# install names rewritten (docs/macos-port.md).
#
# 2026-11-29: created, for the macOS CI.
set -euo pipefail

PREFIX="${1:?usage: php-macos.sh <prefix> | --deps}"
PHP_VERSION=8.5.13
PHP_SHA256=607602acaf0c3061818e9916ec44a058e8b3d43959a83862b9cd3ec7bf5b785f
# openssl@4: the one Homebrew's curl, libssh2 and libngtcp2 use, so one OpenSSL is bundled, not 3 and 4 (PHP 8.5.13
# builds and tests with OpenSSL 4.0 and 4.1, per its NEWS)
FORMULAE=(pkgconf libxml2 sqlite zlib libiconv openssl@4 curl oniguruma libsodium icu4c libzip libpng jpeg-turbo
    freetype webp libxslt gmp)

export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_ENV_HINTS=1
brew install --quiet "${FORMULAE[@]}"
if [ "$PREFIX" = "--deps" ]; then exit 0; fi

# Homebrew keeps the ones macOS also has (libxml2, sqlite, zlib, curl, ...) out of /opt/homebrew: their .pc files
PKG_CONFIG_PATH=""
for formula in "${FORMULAE[@]}"; do
    dir="$(brew --prefix "$formula")/lib/pkgconfig"
    if [ -d "$dir" ]; then PKG_CONFIG_PATH="${PKG_CONFIG_PATH:+$PKG_CONFIG_PATH:}$dir"; fi
done
export PKG_CONFIG_PATH

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
curl -fsSL -o "$work/php.tar.xz" "https://www.php.net/distributions/php-${PHP_VERSION}.tar.xz"
echo "${PHP_SHA256}  $work/php.tar.xz" | shasum -a 256 -c -
mkdir "$work/php"
tar -xJf "$work/php.tar.xz" -C "$work/php" --strip-components=1
cd "$work/php"

./configure --prefix="$PREFIX" --disable-all --enable-embed=shared --enable-zts --disable-cgi --disable-phpdbg \
    --without-pear --with-config-file-scan-dir= \
    --enable-bcmath --enable-ctype --enable-filter --with-iconv="$(brew --prefix libiconv)" --with-libxml \
    --enable-dom --enable-xml --enable-xmlreader --enable-xmlwriter --enable-simplexml --enable-session --with-zlib \
    --enable-phar --enable-tokenizer --enable-pdo --enable-posix \
    --with-sqlite3=shared --with-pdo-sqlite=shared --enable-mbstring=shared --enable-gd=shared --with-freetype \
    --with-jpeg --with-webp --enable-fileinfo=shared --with-zip=shared --enable-exif=shared --with-xsl=shared \
    --enable-mysqlnd --with-pdo-mysql=shared,mysqlnd --with-mysqli=shared,mysqlnd --with-openssl=shared \
    --with-curl=shared --with-sodium=shared --enable-intl=shared --enable-sockets=shared \
    --with-gmp=shared,"$(brew --prefix gmp)" --enable-soap=shared
# PHP's bundled libtool links the extensions and libphp with -flat_namespace -undefined suppress unless
# MACOSX_DEPLOYMENT_TARGET is a 10.x: every symbol is then bound to the first loaded library that has the name. In an
# app with a webview that is Apple's own: openssl.so's SSL_CTX_new ran libboringssl's (WebKit loads it) and crashed
# (2026-11-29, CI). A two-level namespace binds each import to the library it was linked against; PHP's own symbols,
# which the extensions do not link, stay dynamic_lookup.
echo "== flat namespace in libtool: $(grep -c 'flat_namespace' libtool || true) line(s)"
perl -pi -e 's/(?:\\?\$\{wl\}|-Wl,)?-flat_namespace\s*//g; s/(-undefined\s+(?:\\?\$\{wl\}|-Wl,)?)suppress/${1}dynamic_lookup/g' \
    libtool Makefile
make -j"$(sysctl -n hw.ncpu)"
make install
cp LICENSE "$PREFIX/LICENSE"

for file in "$PREFIX/lib/libphp.dylib" "$("$PREFIX/bin/php-config" --extension-dir)"/*.so; do
    if ! otool -hv "$file" | grep -q TWOLEVEL; then
        echo "$file: linked with a flat namespace" >&2
        exit 1
    fi
done

ls -l "$PREFIX"/lib/libphp*
"$PREFIX/bin/php" -n -m | tr '\n' ' '
echo

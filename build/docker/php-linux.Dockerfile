# The PHP runtime for every noirapi desktop app on Linux: one image, each app picks its extensions.
#
# php.net publishes no Linux binaries, only the source (with its SHA-256), so this image compiles the pinned official
# release: **thread-safe** (PHP runs inside the shell on several threads) with the **embed** SAPI as `libphp.so`,
# which the shell loads, into /opt/php (headers and php-config too: crates/noirapi-php compiles against them). Running
# it copies libphp.so, the extensions an app asks for (EXTENSIONS) and the libraries they load to /out
# (php-linux-pick.sh), each with an rpath into the app's own php/lib, so nothing is taken from the distribution:
#
#   docker build -t noirapi-desktop-php-linux:8.5.14-ts -f build/docker/php-linux.Dockerfile build/docker
#   docker run --rm -e EXTENSIONS="pdo_sqlite mbstring" -v "$PWD/build/php-linux:/out" noirapi-desktop-php-linux:8.5.14-ts
#
# The same version as the Windows image (php.Dockerfile): bump both together. Built in as on Windows (no .so):
# bcmath, ctype, filter, iconv, dom, xml*, simplexml, session, zlib, phar, tokenizer, mysqlnd, Zend OPcache (always
# compiled in since PHP 8.5), and posix (Linux only: noirapi calls posix_isatty()); json, hash, pcre, random, reflection, spl, standard are always there. Everything else is an extension the
# app lists, as on Windows. No php.ini: the shell passes every setting. Debian 12 (glibc 2.36): the oldest glibc the
# app's exe needs as well, as long as the shell is built on a newer one.
#
# 2026-11-28: created, for the Linux build (Debian's libphp is not thread-safe and has no phar).
FROM debian:bookworm-20261218-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c

ARG PHP_VERSION=8.5.14
ARG PHP_SHA256=1aa2b57cb65747377cb76c54c21780b6fb5b1906af431f8e2812e5ab3435e17e

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl xz-utils build-essential pkg-config patchelf \
      libxml2-dev libsqlite3-dev zlib1g-dev libssl-dev libcurl4-openssl-dev libonig-dev libsodium-dev libicu-dev \
      libzip-dev libpng-dev libjpeg-dev libfreetype-dev libwebp-dev libxslt1-dev libgmp-dev \
 && rm -rf /var/lib/apt/lists/*

RUN set -eu; \
    curl -fsSL -o /tmp/php.tar.xz "https://www.php.net/distributions/php-${PHP_VERSION}.tar.xz"; \
    echo "${PHP_SHA256}  /tmp/php.tar.xz" | sha256sum -c -; \
    mkdir /tmp/php && tar -xJf /tmp/php.tar.xz -C /tmp/php --strip-components=1 && rm /tmp/php.tar.xz; \
    cd /tmp/php; \
    ./configure --prefix=/opt/php --disable-all --enable-embed=shared --enable-zts --disable-cgi --disable-phpdbg \
      --without-pear --with-config-file-scan-dir= \
      --enable-bcmath --enable-ctype --enable-filter --with-iconv --with-libxml --enable-dom --enable-xml \
      --enable-xmlreader --enable-xmlwriter --enable-simplexml --enable-session --with-zlib --enable-phar \
      --enable-tokenizer --enable-pdo --enable-posix \
      --with-sqlite3=shared --with-pdo-sqlite=shared --enable-mbstring=shared --enable-gd=shared --with-freetype \
      --with-jpeg --with-webp --enable-fileinfo=shared --with-zip=shared --enable-exif=shared --with-xsl=shared \
      --enable-mysqlnd --with-pdo-mysql=shared,mysqlnd --with-mysqli=shared,mysqlnd --with-openssl=shared \
      --with-curl=shared --with-sodium=shared --enable-intl=shared --enable-sockets=shared --with-gmp=shared \
      --enable-soap=shared; \
    make -j"$(nproc)"; \
    make install; \
    cp LICENSE /opt/php/LICENSE; \
    cd / && rm -rf /tmp/php; \
    /opt/php/bin/php -n -m | tr '\n' ' '; echo

COPY php-linux-pick.sh /usr/local/bin/php-pick
RUN chmod +x /usr/local/bin/php-pick

CMD ["php-pick"]

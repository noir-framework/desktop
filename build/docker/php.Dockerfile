# The PHP runtime for every noirapi desktop app on Windows: one image, each app picks its extensions.
#
# Compiling PHP for Windows needs Microsoft's compiler (MSVC) and the PHP SDK on Windows, which a Linux container
# cannot run. This image *assembles* the official build from windows.php.net instead: it downloads the pinned
# **thread-safe** x64 zip (PHP runs inside the shell on several threads: the plan E1), checks its sha256 (from
# https://downloads.php.net/~windows/releases/releases.json) and keeps the whole build in /opt/php-full. Running it
# copies php8ts.dll and the extensions an app asks for
# (EXTENSIONS, with the DLLs they load) to /out:
#
#   docker build -t noirapi-desktop-php-win:8.5.13-ts -f build/docker/php.Dockerfile build/docker
#   docker run --rm -e EXTENSIONS="pdo_sqlite mbstring" -v "$PWD/build/php-win:/out" noirapi-desktop-php-win:8.5.13-ts
#
# The shell links against the same build's devel pack (tauri.Dockerfile: PHP_WIN_DEVEL_SHA256): bump both together.
#
# Built into php8ts.dll on Windows (no extension DLL): bcmath, ctype, filter, json, tokenizer, iconv, dom, xml*, session, zlib,
# phar, Zend OPcache (always compiled in since PHP 8.5). Not available on Windows: posix, pcntl. No php.ini: the
# shell passes every setting. The VS17 build needs the Visual C++ 2015-2022 runtime (vcruntime140.dll,
# vcruntime140_1.dll, msvcp140.dll), present on current Windows 10/11.
#
# Adapted from an earlier app's desktop/docker/php.Dockerfile (2026-11-27), which kept a fixed set of four extensions.
# 2026-11-28: the thread-safe build instead of NTS, for PHP inside the shell.
FROM debian:bookworm-20261123-slim

ARG PHP_VERSION=8.5.13
ARG PHP_SHA256=792fe1553895ee98f9bc3c9d50c539910f7d0066676a6523207ca91429d4d475

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl unzip \
 && rm -rf /var/lib/apt/lists/*

# the current release lives in releases/, an older one moves to releases/archives/
RUN set -eu; \
    zip="php-${PHP_VERSION}-Win32-vs17-x64.zip"; \
    curl -fsSL -o /tmp/php.zip "https://downloads.php.net/~windows/releases/${zip}" \
      || curl -fsSL -o /tmp/php.zip "https://downloads.php.net/~windows/releases/archives/${zip}"; \
    echo "${PHP_SHA256}  /tmp/php.zip" | sha256sum -c -; \
    mkdir -p /opt/php-full && unzip -q /tmp/php.zip -d /opt/php-full && rm /tmp/php.zip

COPY php-pick.sh /usr/local/bin/php-pick
RUN chmod +x /usr/local/bin/php-pick

CMD ["php-pick"]

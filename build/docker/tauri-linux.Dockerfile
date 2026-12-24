# Builds the Tauri 2 desktop shell for Linux x64 and bundles the .deb, natively, on Debian 12: the glibc the app is
# compiled against (2.36) is the oldest it runs on (docs/linux-notes.md), so the base stays old on purpose.
#
#   docker build -t noirapi-desktop-tauri-linux:2.13.1 -f build/docker/tauri-linux.Dockerfile build/docker
#
# PHP comes from the noirapi-desktop-php-linux image (/opt/php: headers and php-config for crates/noirapi-php, which
# links libphp.so; the app ships its own copy in php/). Build that image first. Versions as tauri.Dockerfile's: bump
# them together.
#
# 2026-11-28: created, for the Linux build (build-linux.sh).
ARG PHP_IMAGE=noirapi-desktop-php-linux:8.5.14-ts
FROM ${PHP_IMAGE} AS php

FROM rust:1.100.1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a

ARG TAURI_CLI_VERSION=2.13.1

# WebKitGTK 4.1 and GTK 3 (Tauri's Linux webview), the .deb bundler's tools (dpkg, file), php-cli for the build's
# Tauri config (tauri-config.php)
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl pkg-config libssl-dev build-essential file \
      libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev libxdo-dev dpkg-dev fakeroot \
      php-cli \
 && rm -rf /var/lib/apt/lists/*

RUN cargo install --locked tauri-cli --version "${TAURI_CLI_VERSION}" \
 && rm -rf /usr/local/cargo/registry /usr/local/cargo/git

COPY --from=php /opt/php /opt/php
ENV PHP_CONFIG=/opt/php/bin/php-config

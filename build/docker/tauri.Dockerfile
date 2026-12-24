# Cross-compiles the Tauri 2 desktop shell for Windows x64 on Linux, as in Tauri's guide "Windows installer
# cross-compilation from Linux": cargo-xwin downloads the MSVC CRT + Windows SDK libraries (accepting Microsoft's
# licence) and links with clang/lld; makensis builds the installer (NSIS only: WiX/MSI needs Windows).
#
#   docker build -t noirapi-desktop-tauri:2.13.1-embed -f build/docker/tauri.Dockerfile build/docker
#
# Every version is pinned; bump them together and rebuild. The build layers come first and the gate's tools after
# them, so a change to the tools does not rebuild the toolchain.
# trixie, not bookworm: Tauri's NSIS template includes Win\RestartManager.nsh, which bookworm's NSIS 3.08 lacks
# (trixie has NSIS 3.11)
FROM rust:1.100.1-slim-trixie@sha256:ad7ede69a91f2774ba938f9beeb7971568f056854f269b7be7b27cfb4d72062e

ARG TAURI_CLI_VERSION=2.13.1
ARG CARGO_XWIN_VERSION=0.25.0

# nsis: makensis; lld/llvm/clang: the MSVC-compatible toolchain cargo-xwin drives (clang-cl, lld-link, llvm-lib,
# llvm-rc for the Windows resources: icon, version info, manifest)
RUN apt-get update \
 && apt-get install -y --no-install-recommends nsis lld llvm clang ca-certificates curl pkg-config libssl-dev \
 && rm -rf /var/lib/apt/lists/* \
 && for t in llvm-rc llvm-lib llvm-dlltool; do \
        [ -e /usr/bin/$t ] || ln -s "$(ls /usr/lib/llvm-*/bin/$t | head -1)" /usr/bin/$t; \
    done \
 && [ -e /usr/bin/clang-cl ] || ln -s "$(ls /usr/lib/llvm-*/bin/clang | head -1)" /usr/bin/clang-cl \
 && [ -e /usr/bin/lld-link ] || ln -s "$(ls /usr/lib/llvm-*/bin/lld-link | head -1)" /usr/bin/lld-link

RUN rustup target add x86_64-pc-windows-msvc \
 && cargo install --locked cargo-xwin --version "${CARGO_XWIN_VERSION}" \
 && cargo install --locked tauri-cli --version "${TAURI_CLI_VERSION}" \
 && rm -rf /usr/local/cargo/registry /usr/local/cargo/git

# The Rust gate (build/scripts/gate.sh): rustfmt + clippy, cargo-deny (advisories, licences, sources),
# cargo-machete (unused dependencies), cargo-outdated. Tauri's Linux libraries (WebKitGTK, GTK) so the shell's
# tests and a Linux clippy run here; php-cli for staging-time scripts.
ARG CARGO_DENY_VERSION=0.22.3
ARG CARGO_MACHETE_VERSION=0.10.1
ARG CARGO_OUTDATED_VERSION=0.20.0
RUN apt-get update \
 && apt-get install -y --no-install-recommends libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev \
        libayatana-appindicator3-dev libxdo-dev php-cli \
 && rm -rf /var/lib/apt/lists/* \
 && rustup component add rustfmt clippy \
 && cargo install --locked cargo-deny --version "${CARGO_DENY_VERSION}" \
 && cargo install --locked cargo-machete --version "${CARGO_MACHETE_VERSION}" \
 && cargo install --locked cargo-outdated --version "${CARGO_OUTDATED_VERSION}" \
 && rm -rf /usr/local/cargo/registry /usr/local/cargo/git

# git: cargo-deny fetches the RustSec advisory database with the git binary
RUN apt-get update \
 && apt-get install -y --no-install-recommends git \
 && rm -rf /var/lib/apt/lists/*

# PHP inside the shell (crates/noirapi-php/build.rs): for Windows, the official thread-safe build's
# devel pack (headers, php8ts.lib), pinned by its sha256 from https://downloads.php.net/~windows/releases/releases.json
# and bumped with build/docker/php.Dockerfile; for the Linux tests, Debian's NTS libphp and headers
ARG PHP_WIN_VERSION=8.5.14
ARG PHP_WIN_DEVEL_SHA256=da2d07e48b939ce5a4623a5a938a7347abc7a869b402271f9c564d793494bb0e
RUN apt-get update \
 && apt-get install -y --no-install-recommends libphp8.4-embed php8.4-dev unzip \
 && rm -rf /var/lib/apt/lists/* \
 && zip="php-devel-pack-${PHP_WIN_VERSION}-Win32-vs17-x64.zip" \
 && { curl -fsSL -o /tmp/devel.zip "https://downloads.php.net/~windows/releases/${zip}" \
      || curl -fsSL -o /tmp/devel.zip "https://downloads.php.net/~windows/releases/archives/${zip}"; } \
 && echo "${PHP_WIN_DEVEL_SHA256}  /tmp/devel.zip" | sha256sum -c - \
 && unzip -q /tmp/devel.zip -d /opt \
 && mv "/opt/php-${PHP_WIN_VERSION}-devel-vs17-x64" /opt/php-devel-win \
 && rm /tmp/devel.zip

# the cargo registry, the xwin SDK cache and the target dir live in named volumes (see build/scripts/build.sh)
ENV CARGO_TARGET_DIR=/target \
    PHP_DEVEL_DIR=/opt/php-devel-win \
    PHP_CONFIG=php-config8.4 \
    XWIN_CACHE_DIR=/xwin-cache \
    XWIN_ACCEPT_LICENSE=1

WORKDIR /work

# Cross-compiles the Tauri 2 desktop shell for Windows x64 on Linux, as in Tauri's guide "Windows installer
# cross-compilation from Linux": cargo-xwin downloads the MSVC CRT + Windows SDK libraries (accepting Microsoft's
# licence) and links with clang/lld; makensis builds the installer (NSIS only: WiX/MSI needs Windows).
#
#   docker build -t noirapi-desktop-tauri:2.12.6 -f build/docker/tauri.Dockerfile build/docker
#
# Every version is pinned; bump them together and rebuild. The first layers are an earlier app's desktop/docker/
# tauri.Dockerfile, byte for byte, so Docker reuses that image's layers; the gate's tools come after them.
# trixie, not bookworm: Tauri's NSIS template includes Win\RestartManager.nsh, which bookworm's NSIS 3.08 lacks
# (trixie has NSIS 3.11)
FROM rust:1.99.1-slim-trixie

ARG TAURI_CLI_VERSION=2.12.6
ARG CARGO_XWIN_VERSION=0.24.2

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
# tests and a Linux clippy run here; php-cli for noirapi-shell-php's tests against a real `php -S`.
ARG CARGO_DENY_VERSION=0.22.1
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

# the cargo registry, the xwin SDK cache and the target dir live in named volumes (see build/scripts/build.sh)
ENV CARGO_TARGET_DIR=/target \
    XWIN_CACHE_DIR=/xwin-cache \
    XWIN_ACCEPT_LICENSE=1

WORKDIR /work

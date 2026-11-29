#!/usr/bin/env bash
# Replaces build/ca/cacert.pem with the CA bundle of a given date from curl.se (Mozilla's root certificates as PEM, the
# file curl and most PHP projects ship), after checking it against the SHA-256 curl.se publishes for the current one:
#
#   build/ca/update.sh 2026-11-05     (the dates: https://curl.se/docs/caextract.html)
#
# Every app build copies it into php/ (build.sh, build-linux.sh), where the integrity list covers it, and the shell
# points PHP's curl.cainfo and openssl.cafile at it (noirapi-shell-php, settings::ca_bundle). Commit both files.
set -euo pipefail

DATE=${1:?usage: update.sh <YYYY-MM-DD>}
DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

curl -fsSL -o "$TMP/cacert.pem" "https://curl.se/ca/cacert-$DATE.pem"
curl -fsSL -o "$TMP/current.sha256" "https://curl.se/ca/cacert.pem.sha256"
sum=$(sha256sum "$TMP/cacert.pem" | cut -d' ' -f1)
if ! grep -q "^$sum " "$TMP/current.sha256"; then
    echo "cacert-$DATE.pem ($sum) is not the current bundle curl.se lists: $(cat "$TMP/current.sha256")" >&2
    exit 1
fi
cp "$TMP/cacert.pem" "$DIR/cacert.pem"
echo "$sum  cacert.pem" > "$DIR/cacert.pem.sha256"
echo "build/ca/cacert.pem: $DATE, $(grep -c 'BEGIN CERTIFICATE' "$DIR/cacert.pem") certificates, sha256 $sum"

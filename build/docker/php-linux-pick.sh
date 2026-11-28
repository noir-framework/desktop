#!/bin/sh
# Copies libphp.so (php/ once installed, loaded by the shell by its full path) and the extensions in $EXTENSIONS
# (php/ext/<name>.so) from /opt/php to /out, with every library they load that is not part of the C runtime
# (php/lib/), found with ldd, recursively. Each copied file's rpath points into php/lib ($ORIGIN), so the app never
# loads a distribution's libssl, libicu or libxml2 of another version. Then hands the files to HOST_UID:HOST_GID. See
# php-linux.Dockerfile.
set -eu

OUT=/out
EXT_DIR=$(/opt/php/bin/php-config --extension-dir)
mkdir -p "$OUT/ext" "$OUT/lib"
cp /opt/php/lib/libphp.so "$OUT/"
cp /opt/php/LICENSE "$OUT/license.txt"

for e in ${EXTENSIONS:-}; do
    if [ ! -f "$EXT_DIR/$e.so" ]; then
        echo "php-pick: no extension $e in this build ($EXT_DIR/$e.so)" >&2
        exit 1
    fi
    cp "$EXT_DIR/$e.so" "$OUT/ext/"
done

# the C runtime and the loader: every Linux has its own, and they must be the system's
system_lib() {
    case "$1" in
        linux-vdso.so.* | ld-linux*.so.* | libc.so.* | libm.so.* | libdl.so.* | libpthread.so.* | librt.so.* \
            | libresolv.so.* | libutil.so.* | libgcc_s.so.* | libstdc++.so.*) return 0 ;;
        *) return 1 ;;
    esac
}

# libraries of every ELF in /out, until no new one appears
while :; do
    added=0
    for elf in "$OUT"/libphp.so "$OUT"/ext/*.so "$OUT"/lib/*.so*; do
        [ -f "$elf" ] || continue
        for lib in $(ldd "$elf" 2>/dev/null | awk '/=> \//{print $3}'); do
            name=$(basename "$lib")
            system_lib "$name" && continue
            [ "$name" = libphp.so ] && continue
            [ -f "$OUT/lib/$name" ] && continue
            cp -L "$lib" "$OUT/lib/$name"
            added=1
        done
    done
    [ "$added" = 1 ] || break
done

# no debug symbols (libphp.so: 49 MB -> about a fifth)
strip --strip-unneeded "$OUT/libphp.so" "$OUT"/ext/*.so "$OUT"/lib/*.so* 2>/dev/null || true
patchelf --set-rpath '$ORIGIN/lib' "$OUT/libphp.so"
for f in "$OUT"/ext/*.so; do [ -f "$f" ] && patchelf --set-rpath '$ORIGIN/../lib' "$f"; done
for f in "$OUT"/lib/*.so*; do [ -f "$f" ] && patchelf --set-rpath '$ORIGIN' "$f"; done

chown -R "${HOST_UID:-0}:${HOST_GID:-0}" "$OUT"
echo "php-pick: libphp.so + [${EXTENSIONS:-}] + $(ls "$OUT/lib" | wc -l) libraries -> $OUT"

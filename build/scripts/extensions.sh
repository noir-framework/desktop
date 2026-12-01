#!/usr/bin/env bash
# The PHP extensions every app gets, whatever its desktop.conf lists (PHP_EXTENSIONS):
#
#   sodium   libsodium: signatures, sealed boxes, password hashing, so a signed licence or lease can be checked in any
#            app on the shell (Windows: php_sodium.dll and libsodium.dll, covered by the integrity list)
#
# Sourced by build.sh, build-linux.sh, build-macos.sh and the CI workflows:
#
#   PHP_EXTENSIONS=$(with_baseline_extensions ${PHP_EXTENSIONS:-})

BASELINE_EXTENSIONS="sodium"

# The app's list, then each baseline extension it lacks.
with_baseline_extensions() {
    local list=" $* " extension
    for extension in $BASELINE_EXTENSIONS; do
        case "$list" in
            *" $extension "*) ;;
            *) list="$list$extension " ;;
        esac
    done
    # shellcheck disable=SC2086 # word splitting trims the spaces
    echo $list
}

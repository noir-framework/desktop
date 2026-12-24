#!/usr/bin/env bash
# Stages one app for the desktop and seals it into app.phar:
#
#   build/scripts/stage-app.sh <app desktop dir>        e.g. ../myapp/desktop, examples/hello
#
# The app's desktop dir holds desktop.conf (sourced; see examples/hello/desktop.conf) and, when it has them,
# templates/<CONFIG_NAME>.neon.tpl (its desktop config), templates/router.app.php (its router rules) and the hook
# scripts PRE_STAGE (run in APP_ROOT before staging, e.g. building an SPA) and POST_STAGE (run in the staged copy, e.g.
# trimming fonts). Into <desktop>/build/:
#
#   app/       APP_ROOT's STAGE_PATHS; with a composer.json, a production vendor/ (composer install --no-dev
#              --classmap-authoritative); htdocs/router.php (build/templates/router.php); the desktop config;
#              prebuilt/ (noirapi prebuild) when the app is on noirapi/framework
#   app.phar   all of it (build-phar.php; no phar signature: the shell checks the file's SHA-256 at launch), once
#              trim.php has taken out what the app never runs (DROP_PACKAGES in desktop.conf names whole packages),
#              shared-state-check.php has found no putenv() and no persistent connection in the app's own code, and
#              staged-leaks.sh no path of this PC, key or server config
#   source-key with ENCRYPT_SOURCE=1 in desktop.conf: the app's own PHP is encrypted in app.phar (encrypt-source.php),
#              and this is its key, new for each build, which the build compiles into noirapi.dll. PLAIN_SOURCE=1 in
#              the environment leaves it plain (dev-deploy.sh, whose app.phar has to run with the installed DLL)
#   build-id   compiled into the shell: temp\ is emptied when it changes
#
# noirapi/framework normally comes from Packagist. While the framework is changed alongside the app it may come from a
# Composer path repository (../noirapi, symlinked in the dev checkout): it is then mirrored (COMPOSER_MIRROR_PATH_REPOS=1)
# so the bundle holds real files, without that repo's .git or vendor/.
#
# What is staged, the config and the hooks come from desktop.conf (e.g. trimming an app's PDF fonts is a POST_STAGE
# hook).
set -euo pipefail

SHELL_REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
DESKTOP=$(cd "${1:?usage: stage-app.sh <app desktop dir>}" && pwd)
# shellcheck source=app-name.sh
source "$SHELL_REPO/build/scripts/app-name.sh"
# shellcheck source=/dev/null
source "$DESKTOP/desktop.conf"
ROOT=$(cd "$DESKTOP/${APP_ROOT:?desktop.conf: APP_ROOT}" && pwd)
OUT="$DESKTOP/build/app"
PHP_BIN=${PHP_BIN:-php8.5}
COMPOSER_BIN=${COMPOSER_BIN:-$(command -v composer || echo /usr/local/bin/composer)}

if [ -n "${PRE_STAGE:-}" ]; then
    echo "== PRE_STAGE: $PRE_STAGE"
    (cd "$ROOT" && "$DESKTOP/$PRE_STAGE")
fi

echo "== staging ${STAGE_PATHS:?desktop.conf: STAGE_PATHS} of $ROOT into $OUT"
rm -rf "$OUT"
mkdir -p "$OUT"
paths=()
for p in $STAGE_PATHS; do
    paths+=("$ROOT/$p")
done
# no dev/test configs and no server's (*.neon.example): the desktop one is written below
rsync -a --exclude '/app/config/*.neon' --exclude '/app/config/*.neon.*' "${paths[@]}" "$OUT/"

if [ -f "$OUT/composer.json" ]; then
    # relative path repositories ("../noirapi") point at the dev checkout: make them absolute in the staged
    # composer.json and composer.lock, and turn off the platform check (ext-posix does not exist on Windows)
    "$PHP_BIN" -r '
        [$out, $root] = [$argv[1], $argv[2]];
        $abs = static fn (string $url): string => str_starts_with($url, "/") ? $url : realpath($root . "/" . $url);
        $json = json_decode(file_get_contents("$out/composer.json"), true, flags: JSON_THROW_ON_ERROR);
        foreach ($json["repositories"] ?? [] as $k => $repo) {
            if (($repo["type"] ?? "") === "path") {
                $json["repositories"][$k]["url"] = $abs($repo["url"]);
                $json["repositories"][$k]["options"]["symlink"] = false;
            }
        }
        $json["config"]["platform-check"] = false;
        file_put_contents("$out/composer.json", json_encode($json, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES) . "\n");
        $lock = json_decode(file_get_contents("$out/composer.lock"), true, flags: JSON_THROW_ON_ERROR);
        foreach (["packages", "packages-dev"] as $list) {
            foreach ($lock[$list] ?? [] as $i => $pkg) {
                if (($pkg["dist"]["type"] ?? "") === "path") {
                    $lock[$list][$i]["dist"]["url"] = $abs($pkg["dist"]["url"]);
                    $lock[$list][$i]["transport-options"] = ["symlink" => false, "relative" => false];
                }
            }
        }
        file_put_contents("$out/composer.lock", json_encode($lock, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES) . "\n");
    ' "$OUT" "$ROOT"

    echo "== composer install --no-dev"
    # its deprecation notices are left out, never its failure (a script of the app's composer.json may be what failed,
    # after vendor/ was written)
    (
        cd "$OUT" && COMPOSER_MIRROR_PATH_REPOS=1 "$PHP_BIN" "$COMPOSER_BIN" install \
            --no-dev --classmap-authoritative --no-interaction --no-progress --ignore-platform-req=ext-posix 2>&1 \
            | { grep -v -i 'deprecat' || true; }
    ) || { echo "composer install failed" >&2; exit 1; }
    test -f "$OUT/vendor/autoload.php" || { echo "composer install failed" >&2; exit 1; }

    # a mirrored framework repo brings its own dev tree along. vendor/noirapi/framework MUST be a real directory
    # inside $OUT before anything is deleted in it: in a dev checkout it can be a symlink to a noirapi checkout, and an
    # rm -rf through that symlink once wiped the framework repo's .git, tests/ and vendor/.
    FW="$OUT/vendor/noirapi/framework"
    if [ -e "$FW" ]; then
        if [ -L "$FW" ] || [ ! -d "$FW" ]; then
            echo "vendor/noirapi/framework is a symlink; refusing to clean it" >&2
            exit 1
        fi
        case "$(realpath "$FW")" in
            "$(realpath "$OUT")"/*) ;;
            *) echo "vendor/noirapi/framework resolves outside $OUT; refusing to clean it" >&2; exit 1 ;;
        esac
        for d in .git vendor tests .idea .phpunit.cache; do
            if [ -L "$FW/$d" ]; then
                echo "$FW/$d is a symlink; refusing to delete through it" >&2
                exit 1
            fi
            rm -rf "${FW:?}/$d"
        done
    fi

    rm -f "$OUT/composer.json" "$OUT/composer.lock"
fi

cp "$SHELL_REPO/build/templates/router.php" "$OUT/htdocs/router.php"
if [ -f "$DESKTOP/templates/router.app.php" ]; then
    cp "$DESKTOP/templates/router.app.php" "$OUT/htdocs/router.app.php"
fi

APP_NAME=$("$PHP_BIN" -r 'echo json_decode(file_get_contents($argv[1]), true)["productName"];' "$DESKTOP/src-tauri/tauri.conf.json")
TEMPLATE="$DESKTOP/templates/${CONFIG_NAME:?desktop.conf: CONFIG_NAME}.neon.tpl"
if [ -f "$TEMPLATE" ]; then
    mkdir -p "$OUT/app/config"
    with_app_name "$APP_NAME" "$TEMPLATE" > "$OUT/app/config/$CONFIG_NAME.neon"
fi

if [ -n "${POST_STAGE:-}" ]; then
    echo "== POST_STAGE: $POST_STAGE"
    (cd "$OUT" && "$DESKTOP/$POST_STAGE")
fi

CONSOLE="$OUT/vendor/noirapi/framework/bin/console.php"
if [ -f "$CONSOLE" ]; then
    echo "== noirapi prebuild $CONFIG_NAME"
    SCRATCH=$(mktemp -d)
    trap 'rm -rf "$SCRATCH"' EXIT
    # the framework's own caches of this run (config cache, logs) go to the scratch dir, not into the archive
    NOIRAPI_ROOT="$OUT" NOIRAPI_DATA="$SCRATCH" "$PHP_BIN" "$CONSOLE" prebuild "$CONFIG_NAME"

    # Latte writes the full path of each template into what it compiles, in a comment: from the app's root on is enough
    if [ -d "$OUT/prebuilt/latte" ]; then
        find "$OUT/prebuilt/latte" -name '*.php' -exec sed -i "s#^/\*\* source: $OUT/#/** source: #" {} +
    fi
fi

echo "== what the app never runs"
# DROP_PACKAGES: names without spaces, split on purpose
# shellcheck disable=SC2086
"$PHP_BIN" "$SHELL_REPO/build/scripts/trim.php" "$OUT" ${DROP_PACKAGES:-}

echo "== shared state"
# the app runs on several PHP threads of one process: no putenv(), no persistent connections in its own code
"$PHP_BIN" "$SHELL_REPO/build/scripts/shared-state-check.php" "$OUT"

echo "== nothing of this PC"
bash "$SHELL_REPO/build/scripts/staged-leaks.sh" "$OUT" "$ROOT" "$DESKTOP" "$SHELL_REPO"

rm -f "$DESKTOP/build/source-key"
if [ "${ENCRYPT_SOURCE:-}" = 1 ] && [ -z "${PLAIN_SOURCE:-}" ]; then
    echo "== the app's own PHP, encrypted"
    "$PHP_BIN" "$SHELL_REPO/build/scripts/encrypt-source.php" "$OUT" "$DESKTOP/build/source-key"
fi

echo "== app.phar"
"$PHP_BIN" -d phar.readonly=0 -d phar.require_hash=0 "$SHELL_REPO/build/scripts/build-phar.php" "$OUT" "$DESKTOP/build/app.phar"

{
    date -u +%Y%m%dT%H%M%SZ
    git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || true
} | paste -sd'-' - > "$DESKTOP/build/build-id"

echo "== staged: $(du -sh "$OUT" | cut -f1), $(find "$OUT" -type f | wc -l) files, build $(cat "$DESKTOP/build/build-id")"

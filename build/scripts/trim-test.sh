#!/usr/bin/env bash
# Tests of trim.php, with an app and a vendor/ made here (php on the PATH, as the gate's image has it).
set -euo pipefail

TRIM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/trim.php"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/app"
fail() { echo "trim: $1" >&2; exit 1; }

# an app that uses acme/used (which uses acme/deep through a trait), and never acme/mail nor acme/mime (which use each other)
fresh() {
    rm -rf "$app"
    mkdir -p "$app/app/config" "$app/htdocs" "$app"/vendor/{bin,composer} \
        "$app"/vendor/acme/{used/{src,docs,tests,Test},deep,mail,mime} "$app"/vendor/noirapi/framework/{bin,Lib/LatteLint}
    echo '<?php namespace App; use Acme\Used\Thing; new Thing; // Acme\Mail\Mailer is only named here' > "$app/app/Main.php"
    echo '<?php require __DIR__ . "/../vendor/autoload.php"; new App\Main;' > "$app/htdocs/index.php"
    echo 'dev: false' > "$app/app/config/hello.desktop.neon"
    echo '<?php namespace Acme\Used; use Acme\{Deep\Helps as H, Mail\Mailer}; class Thing { use H; function m() { return function () use (&$x) {}; } }' \
        > "$app/vendor/acme/used/src/Thing.php"
    echo '<?php namespace Acme\Used\Test; class Kit {}' > "$app/vendor/acme/used/Test/Kit.php"
    echo '<?php namespace Acme\Used\Tests; class ThingTest {}' > "$app/vendor/acme/used/tests/ThingTest.php"
    echo '<?php namespace Acme\Deep; trait Helps {}' > "$app/vendor/acme/deep/Helps.php"
    echo '<?php namespace Acme\Mail; class Mailer { public \Acme\Mime\Part $p; }' > "$app/vendor/acme/mail/Mailer.php"
    echo '<?php namespace Acme\Mime; class Part { public \Acme\Mail\Mailer $m; }' > "$app/vendor/acme/mime/Part.php"
    echo '<?php function used() {}' > "$app/vendor/acme/used/functions.php"
    touch "$app"/vendor/acme/used/{README.md,LICENSE.md,.gitignore,phpunit.xml.dist,data.json,docs/a.md} "$app/vendor/bin/tool"
    touch "$app/vendor/noirapi/framework/bin/console.php" "$app/vendor/noirapi/framework/Lib/LatteLint/X.php"
    for p in used deep mail mime; do echo '{}' > "$app/vendor/acme/$p/composer.json"; done
    classes=(
        'App\\Main|$baseDir . '"'/app/Main.php'"
        'Acme\\Used\\Thing|$vendorDir . '"'/acme/used/src/Thing.php'"
        'Acme\\Used\\Test\\Kit|$vendorDir . '"'/acme/used/Test/Kit.php'"
        'Acme\\Used\\Tests\\ThingTest|$vendorDir . '"'/acme/used/tests/ThingTest.php'"
        'Acme\\Deep\\Helps|$vendorDir . '"'/acme/deep/Helps.php'"
        'Acme\\Mail\\Mailer|$vendorDir . '"'/acme/mail/Mailer.php'"
        'Acme\\Mime\\Part|$vendorDir . '"'/acme/mime/Part.php'"
    )
    {
        printf '<?php\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\nreturn array(\n'
        for c in "${classes[@]}"; do printf "    '%s' => %s,\n" "${c%%|*}" "${c#*|}"; done
        printf ');\n'
    } > "$app/vendor/composer/autoload_classmap.php"
    {
        printf '<?php\nclass Init {\n    public static $dirs = array (\n        %s =>\n        array (\n            0 => __DIR__ . "/..",\n        ),\n    );\n    public static $classMap = array (\n' "'Acme\\\\Mail\\\\'"
        for c in "${classes[@]}"; do
            path=${c#*|}; path=${path/'$baseDir'/"__DIR__ . '/../..'"}; path=${path/'$vendorDir'/"__DIR__ . '/..'"}
            printf "        '%s' => %s,\n" "${c%%|*}" "$path"
        done
        printf '    );\n}\n'
    } > "$app/vendor/composer/autoload_static.php"
    printf '<?php\n$vendorDir = dirname(__DIR__);\nreturn array(\n    "x" => $vendorDir . "/acme/used/functions.php",\n);\n' \
        > "$app/vendor/composer/autoload_files.php"
}
trim() { out=$(php "$TRIM" "$app" "$@" 2>&1); }
refused() { # <what the message must hold> <packages…>
    local want=$1
    shift
    if trim "$@"; then fail "passed, wanted: $want"; fi
    grep -qF -- "$want" <<< "$out" || fail "wanted: $want; got: $out"
}
gone() { for f in "$@"; do [ ! -e "$app/$f" ] || fail "$f is still there"; done; }
there() { for f in "$@"; do [ -e "$app/$f" ] || fail "$f is gone"; done; }

fresh
trim || fail "a plain trim failed: $out"
gone vendor/bin vendor/acme/used/{docs,tests,Test,README.md,.gitignore,phpunit.xml.dist} vendor/noirapi/framework/{bin,Lib/LatteLint}
there vendor/acme/used/{LICENSE.md,data.json,src/Thing.php,functions.php} vendor/acme/mail/Mailer.php app/Main.php
grep -q 'leaves them out): acme/mail acme/mime$' <<< "$out" || fail "the unused packages are not named: $out"
for map in classmap static; do
    if grep -q ThingTest "$app/vendor/composer/autoload_$map.php"; then fail "a removed class is still in the $map"; fi
    grep -q 'Used.*Thing.php' "$app/vendor/composer/autoload_$map.php" || fail "a class left the $map"
done

fresh
trim acme/mail acme/mime || fail "unused packages were refused: $out"
gone vendor/acme/mail vendor/acme/mime
if grep -q 'Mailer.php' "$app"/vendor/composer/autoload_{classmap,static}.php; then fail "a removed class is still in a map"; fi
grep -q "'Acme.*Mail.*' =>\$" "$app/vendor/composer/autoload_static.php" || fail "a line that is no class left the static map"

# still used: by the app, by a library (a trait), by a string, by the config
fresh
refused "acme/used is used: app/Main.php names Acme\\Used\\Thing" acme/mail acme/used
there vendor/acme/mail vendor/acme/used/README.md
refused "acme/deep is used: vendor/acme/used/src/Thing.php names Acme\\Deep\\Helps (from app/Main.php" acme/deep
echo "<?php return ['mailer' => 'Acme\\\\Mail\\\\Mailer'];" > "$app/app/di.php"
refused "acme/mail is used: app/di.php names Acme\\Mail\\Mailer" acme/mail
fresh
echo 'mailer: Acme\Mail\Mailer' > "$app/app/config/hello.desktop.neon"
refused "acme/mail is used: app/config/hello.desktop.neon names" acme/mail

# a folder of tests that the app does use stays
fresh
echo '<?php new \Acme\Used\Tests\ThingTest;' > "$app/app/Kit.php"
trim || fail "$out"
there vendor/acme/used/tests/ThingTest.php
gone vendor/acme/used/docs
grep -qF 'kept vendor/acme/used/tests (used: ' <<< "$out" || fail "not said that a folder stays: $out"

fresh
refused "acme/none is not installed" acme/none
refused "../x is not a package's name" ../x
refused "runs at every start" acme/used

# never through a link
fresh
mkdir -p "$work/checkout/docs"; touch "$work/checkout/docs/keep.md"
rm -rf "$app/vendor/acme/deep"; ln -s "$work/checkout" "$app/vendor/acme/deep"
if trim; then fail "a linked package was trimmed"; fi
[ -f "$work/checkout/docs/keep.md" ] || fail "deleted through a link"

fresh; rm -rf "$app/vendor"
trim || fail "an app without vendor/ was refused: $out"
refused "the app has no vendor/" acme/used

echo "trim: ok"

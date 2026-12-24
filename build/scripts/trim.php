<?php

/*
 * Takes out of a staged app what it never runs, before it is packed into app.phar (stage-app.sh, after noirapi prebuild):
 *
 *     php build/scripts/trim.php <staged app dir> [<vendor/package>…]
 *
 * 1. What libraries carry for their own developers, for every app: vendor/bin, and at the top of each package its docs,
 *    tests, examples, readmes, changelogs and tool settings; noirapi/framework's command line (bin/, Rector/,
 *    Lib/LatteLint/). Licences stay: they have to go along. A folder the app's code does lead into stays too.
 * 2. The packages the app names (desktop.conf, DROP_PACKAGES): the ones Composer has to install and this app never uses,
 *    e.g. a mailer in an app that sends no mail. **The build fails when the app's code still leads to one of them**,
 *    with the file and the class.
 *
 * What the code leads to: every PHP file of the app (all but vendor/) and Composer's autoload files, then every class
 * they name, the classes those files name, and so on, through Composer's class map. PHP's own tokens are read: names in
 * code (namespace and `use` resolved), and strings that are a class's full name; also full names in app/config/*.neon.
 * A comment is not a use. A name put together at run time ('App\\' . $x) cannot be seen: run the app's tests on a
 * trimmed copy after a change to DROP_PACKAGES.
 *
 * The removed classes leave Composer's class map as well, so class_exists() says no instead of failing on a missing file.
 * At the end the packages that nothing leads to are listed: candidates for DROP_PACKAGES.
 *
 * Tests: trim-test.sh.
 *
 * 2026-12-24: created. A third of an archive's files was never used.
 */

declare(strict_types=1);

/** Folders at the top of a package, for its developers (lower case). */
const DEV_DIRS = ['test', 'tests', 'doc', 'docs', 'example', 'examples', 'benchmark', 'benchmarks', '.github', '.phpdoc', '.git'];
/** Files at the top of a package, for its developers. */
const DEV_FILES = '/^(\.(?!phpstorm\.meta\.php$).*|.*\.(md|rst|dist)|(phpunit|psalm|phpstan|phpcs|phpmd|phpdoc|psalm-baseline|sbom).*\.(xml|neon|ya?ml|json)|(renovate|package|package-lock)\.json|properdocs\.yml|makefile|dockerfile)$/i';
/** What has to go along with a library, whatever else its name matches. */
const LICENCE = '/(licen[cs]e|copying|copyright|notice|authors|patents)/i';
/** noirapi/framework's own command line and checks: nothing of an installed app runs them. */
const DEV_PATHS = ['vendor/bin', 'vendor/noirapi/framework/bin', 'vendor/noirapi/framework/Rector', 'vendor/noirapi/framework/Lib/LatteLint'];

const NAMES = [T_STRING, T_NAME_QUALIFIED, T_NAME_FULLY_QUALIFIED, T_NAME_RELATIVE];

$app = rtrim((string) realpath($argv[1] ?? ''), '/');
$named = array_values(array_unique(array_slice($argv, 2)));
if ($app === '' || ! is_dir($app)) {
    fail('usage: trim.php <staged app dir> [<vendor/package>...]', 2);
}
if (! is_file("$app/vendor/composer/autoload_classmap.php")) {
    $named === [] || fail('DROP_PACKAGES: the app has no vendor/ (no composer.json)');
    echo "trim: no vendor/, nothing to take out\n";
    exit(0);
}

$errors = [];
foreach ($named as $package) {
    if (preg_match('#^[a-z0-9][a-z0-9_.-]*/[a-z0-9][a-z0-9_.-]*$#', $package) !== 1) {
        $errors[] = "DROP_PACKAGES: $package is not a package's name (vendor/package)";
    } elseif (! is_dir("$app/vendor/$package")) {
        $errors[] = "DROP_PACKAGES: $package is not installed: take it off the list";
    }
}
$errors === [] || fail(implode("\n", $errors));

/** @var array<string, string> $classes class (lower case) => its file, from the app's root */
$classes = [];
foreach (require "$app/vendor/composer/autoload_classmap.php" as $class => $file) {
    $classes[strtolower($class)] = relative($app, $file);
}
$autoload = is_file("$app/vendor/composer/autoload_files.php")
    ? array_map(static fn (string $file): string => relative($app, $file), array_values(require "$app/vendor/composer/autoload_files.php"))
    : [];
foreach ($autoload as $file) {
    if (in_array(package($file), $named, true)) {
        $errors[] = 'DROP_PACKAGES: ' . package($file) . " runs at every start of the app ($file): it cannot be left out";
    }
}

$reached = $by = [];
$queue = $autoload;
foreach (files($app, $app) as $file) {
    if (! str_starts_with($file, 'vendor/') && str_ends_with($file, '.php')) {
        $queue[] = $file;
    }
}
foreach (glob("$app/app/config/*.neon") ?: [] as $config) {
    preg_match_all('/[A-Za-z_]\w*(?:\\\\{1,2}\w+)+/', (string) file_get_contents($config), $found);
    foreach ($found[0] as $name) {
        follow(relative($app, $config), str_replace('\\\\', '\\', $name));
    }
}
while (($file = array_pop($queue)) !== null) {
    if (isset($reached[$file]) || ! is_file("$app/$file")) {
        continue;
    }
    $reached[$file] = true;
    foreach (names((string) file_get_contents("$app/$file")) as $name) {
        follow($file, $name);
    }
}

foreach (array_keys($reached) as $file) {
    if (in_array(package($file), $named, true) && isset($by[$file]) && ! in_array(package($by[$file][0]), $named, true)) {
        $errors[] = 'DROP_PACKAGES: ' . package($file) . " is used: {$by[$file][0]} names {$by[$file][1]}" . chain($by[$file][0]);
    }
}
$errors === [] || fail(implode("\n", $errors));

$before = size($app);
$paths = DEV_PATHS;
foreach (glob("$app/vendor/*/*", GLOB_ONLYDIR) ?: [] as $dir) {
    foreach (scandir($dir) ?: [] as $entry) {
        if ($entry === '.' || $entry === '..' || preg_match(LICENCE, $entry) === 1) {
            continue;
        }
        $dev = is_dir("$dir/$entry") ? in_array(strtolower($entry), DEV_DIRS, true) : preg_match(DEV_FILES, $entry) === 1;
        if ($dev) {
            $paths[] = relative($app, "$dir/$entry");
        }
    }
}
$kept = [];
foreach ($paths as $path) {
    foreach (array_keys($reached) as $file) {
        if ($file === $path || str_starts_with($file, "$path/")) {
            $kept[] = "$path (used: $file)";
            continue 2;
        }
    }
    remove($app, $path);
}
foreach ($named as $package) {
    remove($app, "vendor/$package");
    @rmdir(dirname("$app/vendor/$package"));
}
forget_classes($app, $classes);

$after = size($app);
printf("trim: %d of %d files taken out, %.1f of %.1f MB\n", $before[0] - $after[0], $before[0], ($before[1] - $after[1]) / 1048576, $before[1] / 1048576);
foreach ($kept as $path) {
    echo "trim: kept $path\n";
}
$used = array_flip(array_map(package(...), array_merge(array_keys($reached), $autoload)));
$unused = [];
foreach (glob("$app/vendor/*/*/composer.json") ?: [] as $file) {
    $package = package(relative($app, $file));
    isset($used[$package]) || $unused[] = $package;
}
if ($unused !== []) {
    echo 'trim: nothing leads to these packages (DROP_PACKAGES in desktop.conf leaves them out): ' . implode(' ', $unused) . "\n";
}

/** Puts the file of the class on the queue, and notes who named it first. */
function follow(string $from, string $name): void
{
    global $classes, $queue, $by;
    $file = $classes[strtolower(ltrim($name, '\\'))] ?? null;
    if ($file !== null && $file !== $from) {
        $by[$file] ??= [$from, ltrim($name, '\\')];
        $queue[] = $file;
    }
}

/** How the app gets to $file, for a message: " (from a, from b)", the app's own file last. */
function chain(string $file): string
{
    global $by;
    $steps = [];
    while (isset($by[$file]) && count($steps) < 12) {
        $file = $by[$file][0];
        $steps[] = "from $file";
    }

    return $steps === [] ? '' : ' (' . implode(', ', $steps) . ')';
}

/**
 * Every class a file's code may name, as full names: each name with the file's namespace and `use` lines applied, and
 * each string that looks like a full name. More than there are (constants, functions, methods); the class map sorts it out.
 *
 * @return list<string>
 */
function names(string $code): array
{
    $tokens = array_values(array_filter(
        token_get_all($code),
        static fn (array|string $token): bool => ! is_array($token) || ! in_array($token[0], [T_WHITESPACE, T_COMMENT, T_DOC_COMMENT], true),
    ));
    $namespace = '';
    $uses = $found = [];
    $braces = 0;
    $class = null; // the depth a class body began at: `use` in there names a trait
    $pending = false;
    for ($i = 0, $n = count($tokens); $i < $n; $i++) {
        $token = $tokens[$i];
        if (! is_array($token)) {
            if ($token === '{') {
                $braces++;
                if ($pending) {
                    [$class, $pending] = [$class ?? $braces, false];
                }
            } elseif ($token === '}') {
                if ($class === $braces) {
                    $class = null;
                }
                $braces--;
            }
            continue;
        }
        [$id, $text] = $token;
        $before = $tokens[$i - 1] ?? null;
        $member = is_array($before) && in_array($before[0], [T_OBJECT_OPERATOR, T_NULLSAFE_OBJECT_OPERATOR, T_DOUBLE_COLON], true);
        if ($id === T_CURLY_OPEN || $id === T_DOLLAR_OPEN_CURLY_BRACES) {
            $braces++;
        } elseif (in_array($id, [T_CLASS, T_TRAIT, T_INTERFACE, T_ENUM], true) && ! $member) {
            $pending = true;
        } elseif ($id === T_NAMESPACE) {
            $next = $tokens[$i + 1] ?? null;
            $namespace = is_array($next) && in_array($next[0], NAMES, true) ? $next[1] : '';
            $uses = [];
            $i += $namespace === '' ? 0 : 1;
        } elseif ($id === T_USE && $class === null && $before !== ')') {
            // use A\B; use A\B as C; use A\{B, C as D}; use function …; use const …
            $line = [];
            while (++$i < $n && $tokens[$i] !== ';') {
                $line[] = is_array($tokens[$i]) ? $tokens[$i][1] : $tokens[$i];
            }
            $kind = strtolower($line[0] ?? '');
            if ($kind !== 'function' && $kind !== 'const') {
                $uses = imports($line) + $uses;
            }
        } elseif (in_array($id, NAMES, true) && ! $member) {
            if ($id === T_NAME_FULLY_QUALIFIED) {
                $found[] = ltrim($text, '\\');
            } elseif ($id === T_NAME_RELATIVE) {
                $found[] = $namespace . substr($text, strlen('namespace'));
            } else {
                [$first, $rest] = explode('\\', $text, 2) + [1 => null];
                $base = $uses[strtolower($first)] ?? ($namespace === '' ? $first : "$namespace\\$first");
                $found[] = $rest === null ? $base : "$base\\$rest";
            }
        } elseif ($id === T_CONSTANT_ENCAPSED_STRING || $id === T_ENCAPSED_AND_WHITESPACE) {
            $string = str_replace('\\\\', '\\', trim($text, "'\""));
            if (preg_match('/^\\\\?[A-Za-z_]\w*(\\\\\w+)+(::\w+)?$/', $string) === 1) {
                $found[] = explode('::', ltrim($string, '\\'))[0];
            }
        }
    }

    return array_values(array_unique($found));
}

/**
 * A `use` line's parts (without `use` and `;`) as short name (lower case) => full name.
 *
 * @param list<string> $line
 *
 * @return array<string, string>
 */
function imports(array $line): array
{
    $text = implode(' ', $line);
    $prefix = '';
    if (preg_match('/^(.*?)\\\\?\s*\{(.*)\}$/', $text, $group) === 1) {
        [$prefix, $text] = [trim($group[1], '\\ ') . '\\', $group[2]];
    }
    $uses = [];
    foreach (explode(',', $text) as $one) {
        $parts = preg_split('/\s+as\s+/i', trim($one)) ?: [];
        $name = $prefix . trim($parts[0] ?? '', '\\ ');
        if ($name !== $prefix) {
            $short = $parts[1] ?? (strrpos($name, '\\') === false ? $name : substr($name, strrpos($name, '\\') + 1));
            $uses[strtolower(trim($short))] = $name;
        }
    }

    return $uses;
}

/** Takes the classes whose file is gone out of Composer's two class maps (a line each), and reads both back. */
function forget_classes(string $app, array $classes): void
{
    $gone = array_filter($classes, static fn (string $file): bool => ! is_file("$app/$file"));
    foreach (['autoload_classmap.php', 'autoload_static.php'] as $name) {
        $path = "$app/vendor/composer/$name";
        if (! is_file($path)) {
            continue;
        }
        $lines = [];
        foreach (file($path) ?: [] as $line) {
            $entry = preg_match("/^\s+'((?:[^'\\\\]|\\\\.)+)' => (?:\\\$\w+|__DIR__)[^\[]*,\s*$/", $line, $match) === 1;
            if (! $entry || ! isset($gone[strtolower(str_replace('\\\\', '\\', $match[1]))])) {
                $lines[] = $line;
            }
        }
        file_put_contents($path, implode('', $lines));
    }
    foreach (require "$app/vendor/composer/autoload_classmap.php" as $class => $file) {
        is_file($file) || fail("the class map still names $class, whose file is gone");
    }
    exec(escapeshellarg(PHP_BINARY) . ' -l ' . escapeshellarg("$app/vendor/composer/autoload_static.php") . ' 2>&1', $output, $code);
    $code === 0 || fail('autoload_static.php: ' . implode("\n", $output));
}

/** Deletes $path in the app, never through a link: a link itself is what goes. */
function remove(string $app, string $path): void
{
    $full = "$app/$path";
    if (is_link($full) || is_file($full)) {
        unlink($full) || fail("cannot delete $path");

        return;
    }
    if (! is_dir($full)) {
        return;
    }
    // a link higher up would lead out of the staged copy, into a checkout
    realpath($full) === $full || fail("$path resolves outside of the staged app; not deleting it");
    foreach (scandir($full) ?: [] as $entry) {
        if ($entry !== '.' && $entry !== '..') {
            remove($app, "$path/$entry");
        }
    }
    rmdir($full) || fail("cannot delete $path");
}

/** @return iterable<string> every file under $dir, from the app's root */
function files(string $app, string $dir): iterable
{
    foreach (new RecursiveIteratorIterator(new RecursiveDirectoryIterator($dir, FilesystemIterator::SKIP_DOTS)) as $file) {
        if ($file->isFile()) {
            yield relative($app, $file->getPathname());
        }
    }
}

/** @return array{int, int} files and bytes */
function size(string $app): array
{
    $count = $bytes = 0;
    foreach (files($app, $app) as $file) {
        $count++;
        $bytes += (int) filesize("$app/$file");
    }

    return [$count, $bytes];
}

/** "a/b" of vendor/a/b/…, "" for a file of the app. */
function package(string $file): string
{
    $parts = explode('/', $file);

    return $parts[0] === 'vendor' && isset($parts[3]) ? "$parts[1]/$parts[2]" : '';
}

/** $file from the app's root, whatever `..` Composer wrote in it. */
function relative(string $app, string $file): string
{
    $parts = [];
    foreach (explode('/', $file) as $part) {
        if ($part === '..') {
            array_pop($parts);
        } elseif ($part !== '.' && $part !== '') {
            $parts[] = $part;
        }
    }
    $path = '/' . implode('/', $parts);

    return str_starts_with($path, "$app/") ? substr($path, strlen($app) + 1) : $path;
}

function fail(string $why, int $code = 1): never
{
    fwrite(STDERR, preg_replace('/^/m', 'trim: ', $why) . "\n");
    exit($code);
}

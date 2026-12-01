<?php

/*
 * The build's check for code that changes what every PHP thread of the app shares: putenv() and persistent
 * connections. The shell runs the app on a few PHP threads of one process. putenv() changes the environment of that
 * whole process (and on Linux and macOS races the GUI's own threads, which read it without PHP's lock). A persistent
 * connection outlives its request on that thread: one stopped by max_execution_time between a command and its reply
 * leaves the reply for the thread's next request. The shell passes the app's settings to getenv() itself
 * (EmbedOptions::env), and a desktop app's database is SQLite, so neither is needed.
 *
 *     php build/scripts/shared-state-check.php <staged app dir>
 *
 * The app's own code (app/, htdocs/, prebuilt/) fails the build: exit 1, each use with its file and line. vendor/ is
 * listed only: libraries hold such code for the command line (Symfony Console) or as an option nobody sets; the shell
 * refuses putenv() and persistent connections at run time as well (settings.rs, default_settings), so a library that
 * does call one fails there, loudly. PHP's own tokens are read, so a word in a comment or a string is not a use.
 */

declare(strict_types=1);

/** Functions that change the process's environment or open a connection that outlives the request. */
const FUNCTIONS = [
    'putenv' => 'changes the environment of the whole process: pass the value to proc_open()\'s $env instead',
    'pfsockopen' => 'a socket that outlives the request: use fsockopen()',
    'pg_pconnect' => 'a connection that outlives the request: use pg_connect()',
    'odbc_pconnect' => 'a connection that outlives the request: use odbc_connect()',
    'oci_pconnect' => 'a connection that outlives the request: use oci_connect()',
    'db2_pconnect' => 'a connection that outlives the request: use db2_connect()',
];
/** Class constants and constants that ask for a persistent connection. */
const CONSTANTS = [
    'ATTR_PERSISTENT' => 'a PDO connection that outlives the request: leave PDO::ATTR_PERSISTENT off',
    'STREAM_CLIENT_PERSISTENT' => 'a stream that outlives the request: leave the flag off',
];
/** Methods of that name are persistent connects (phpredis' Redis::pconnect(), Memcache::pconnect()). */
const METHODS = ['pconnect' => 'a connection that outlives the request: use connect()'];

const IGNORED = [T_WHITESPACE, T_COMMENT, T_DOC_COMMENT];

/**
 * The uses in one file's code: [line, what, why].
 *
 * @return list<array{int, string, string}>
 */
function uses(string $code): array
{
    $tokens = array_values(array_filter(
        token_get_all($code),
        static fn (array|string $token): bool => ! is_array($token) || ! in_array($token[0], IGNORED, true),
    ));
    $found = [];
    foreach ($tokens as $i => $token) {
        if (! is_array($token) || ! in_array($token[0], [T_STRING, T_NAME_FULLY_QUALIFIED], true)) {
            continue;
        }
        $name = strtolower(ltrim($token[1], '\\'));
        $before = $tokens[$i - 1] ?? null;
        $after = $tokens[$i + 1] ?? null;
        $member = is_array($before) && in_array($before[0], [T_OBJECT_OPERATOR, T_NULLSAFE_OBJECT_OPERATOR, T_DOUBLE_COLON], true);
        $declared = is_array($before) && in_array($before[0], [T_FUNCTION, T_CONST, T_NEW], true);
        $called = $after === '(';

        if ($called && ! $member && ! $declared && isset(FUNCTIONS[$name])) {
            $found[] = [$token[2], $name . '()', FUNCTIONS[$name]];
        } elseif ($called && $member && $before[0] !== T_DOUBLE_COLON && isset(METHODS[$name])) {
            $found[] = [$token[2], '->' . $name . '()', METHODS[$name]];
        } elseif (! $called && ! $declared && isset(CONSTANTS[strtoupper($name)])) {
            $found[] = [$token[2], ($member ? '::' : '') . strtoupper($name), CONSTANTS[strtoupper($name)]];
        }
    }

    return $found;
}

/**
 * Every PHP file under $dir, by its path relative to $root.
 *
 * @return iterable<string, string>
 */
function php_files(string $root, string $dir): iterable
{
    if (! is_dir("$root/$dir")) {
        return;
    }
    $files = new RecursiveIteratorIterator(new RecursiveDirectoryIterator("$root/$dir", FilesystemIterator::SKIP_DOTS));
    foreach ($files as $file) {
        if ($file->isFile() && in_array(strtolower($file->getExtension()), ['php', 'phtml', 'inc'], true)) {
            yield substr($file->getPathname(), strlen($root) + 1) => $file->getPathname();
        }
    }
}

$root = rtrim($argv[1] ?? '', '/');
if ($root === '' || ! is_dir($root)) {
    fwrite(STDERR, "Usage: shared-state-check.php <staged app dir>\n");
    exit(2);
}

$failures = 0;
foreach (['app', 'htdocs', 'prebuilt', 'vendor'] as $dir) {
    foreach (php_files($root, $dir) as $relative => $path) {
        foreach (uses((string) file_get_contents($path)) as [$line, $what, $why]) {
            if ($dir === 'vendor') {
                echo "shared-state: library, allowed (refused at run time if called): $relative:$line $what\n";
                continue;
            }
            fwrite(STDERR, "shared-state: $relative:$line $what: $why\n");
            $failures++;
        }
    }
}

if ($failures > 0) {
    fwrite(STDERR, "shared-state: $failures use(s) in the app's code. The app runs on several PHP threads of one process; "
        . "see docs/php-threads.md (\"putenv() and persistent connections\").\n");
    exit(1);
}
echo "shared-state: the app's code uses neither putenv() nor persistent connections\n";

<?php

/*
 * Packs a staged app (<app>/desktop/build/app, from stage-app.sh) into one archive, <app>/desktop/build/app.phar:
 * app/, vendor/, sql/, htdocs/ (index.php, the shared router, the app's static files) and prebuilt/ (noirapi
 * prebuild: config, routes, ACL, translations, compiled templates), whichever of them the app has. The installer
 * ships it next to php\, and the shell runs it (the stub below) for every request with PHP inside its own process:
 * no loose PHP, CSS or config file.
 *
 *     php -d phar.readonly=0 -d phar.require_hash=0 build/scripts/build-phar.php <app>/desktop/build/app <app>/desktop/build/app.phar
 *
 * Uncompressed on purpose: the installer is LZMA-compressed already, and phar compression (gzip or bzip2, no zstd)
 * costs on every read.
 *
 * **No signature.** PHP checks a phar's signature every time it opens the archive, by hashing the whole file, and a
 * thread-safe PHP opens it again for every request (phar.cache_list does not help: its flag is per thread): ~27 ms a
 * request for a 30 MB archive, against ~1.2 ms without (measured 2026-11-28, PHP 8.5). The signature adds nothing in
 * the shell: it is a checksum kept in the same file, while the shell checks the archive's SHA-256 against the list
 * compiled into its exe at every launch and holds the file so nothing can change it while the app runs
 * (ShellConfig::sealed). PHP has no way to write a phar without one, so it is taken off after the build
 * (unsign(): the manifest's "signed" flag cleared, the signature block cut off the end), and the shell starts PHP with
 * phar.require_hash=0. Run this script with that setting too: it opens the result once to check it.
 *
 * vendor/ and prebuilt/ are optional (an app without Composer, e.g. examples/hello).
 */

declare(strict_types=1);

if (ini_get('phar.readonly') === '1') {
    fwrite(STDERR, "Run with php -d phar.readonly=0\n");
    exit(2);
}

[$app, $pharFile] = [rtrim($argv[1] ?? '', '/'), $argv[2] ?? ''];
foreach (['htdocs/index.php', 'htdocs/router.php'] as $need) {
    if (! file_exists("$app/$need")) {
        fwrite(STDERR, "Usage: build-phar.php <staged, prebuilt app dir> <app.phar>   ($app/$need is missing)\n");
        exit(2);
    }
}

$started = microtime(true);
if (is_file($pharFile)) {
    Phar::unlinkArchive($pharFile);
}

$phar = new Phar($pharFile);
$phar->startBuffering();
$phar->buildFromDirectory($app, '#^' . preg_quote($app, '#') . '/(app|vendor|sql|htdocs|prebuilt)/#');
// The shell runs the archive for every request. It is opened by its full path, never by an alias, so every file has one
// name (OPcache keys, require_once); htdocs/index.php takes the code root from its own directory.
$phar->setStub(<<<'PHP'
    <?php
    return require 'phar://' . strtr(__FILE__, '\\', '/') . '/htdocs/router.php';
    __HALT_COMPILER();
    PHP);
$phar->setSignatureAlgorithm(Phar::SHA256);
$phar->stopBuffering();
$count = count($phar);
unset($phar);

unsign($pharFile);
// the result opens and holds what was packed, read by a PHP of its own (this one keeps the signed archive cached),
// with phar.require_hash=0 as in the shell
$check = 'echo count($p = new Phar($argv[1])), " ", json_encode($p->getSignature()), " ", (int) isset($p["htdocs/router.php"]);';
$read = shell_exec(implode(' ', array_map('escapeshellarg', [PHP_BINARY, '-d', 'phar.require_hash=0', '-r', $check, $pharFile])));
if (trim((string) $read) !== "$count false 1") {
    fwrite(STDERR, "app.phar: the archive without its signature does not read back (got: " . trim((string) $read) . ")\n");
    exit(1);
}

printf("app.phar: %d files, %.1f MB, %.1f s, no signature\n", $count, filesize($pharFile) / 1048576, microtime(true) - $started);

/**
 * Takes the signature off a phar-format archive: clears the manifest's "signed" flag (PHAR_HDR_SIGNATURE) and cuts the
 * signature block off the end (the hash, its type and "GBMB"). The layout, from PHP's phar format: the stub up to
 * __HALT_COMPILER(); and its closing tag with a line end, then the manifest: its length, the file count (4 bytes
 * each), the API version (2), the global flags (4), ...
 */
function unsign(string $file): void
{
    $bytes = (string) file_get_contents($file);
    $fail = static function (string $why) use ($file): never {
        fwrite(STDERR, "$file: cannot take the signature off: $why\n");
        exit(1);
    };

    $halt = strpos($bytes, '__HALT_COMPILER();');
    if ($halt === false) {
        $fail('no __HALT_COMPILER()');
    }
    $manifest = $halt + strlen('__HALT_COMPILER();');
    $close = ' ?' . '>';
    if (substr($bytes, $manifest, 5) === "$close\r\n") {
        $manifest += 5;
    } elseif (substr($bytes, $manifest, 4) === "$close\n") {
        $manifest += 4;
    }
    $flagsAt = $manifest + 4 + 4 + 2;
    $flags = unpack('V', substr($bytes, $flagsAt, 4))[1];
    $signed = 0x10000;
    if (($flags & $signed) === 0 || substr($bytes, -4) !== 'GBMB') {
        $fail('it has no signature where expected');
    }
    $length = [1 => 16, 2 => 20, 3 => 32, 4 => 64][unpack('V', substr($bytes, -8, 4))[1]] ?? null;
    if ($length === null) {
        $fail('an unknown signature type');
    }

    $bytes = substr_replace($bytes, pack('V', $flags & ~$signed), $flagsAt, 4);
    file_put_contents($file, substr($bytes, 0, -($length + 8)));
}

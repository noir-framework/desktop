<?php

/*
 * Packs a staged app (<app>/desktop/build/app, from stage-app.sh) into one archive, <app>/desktop/build/app.phar:
 * app/, vendor/, sql/, htdocs/ (index.php, the shared router, the app's static files) and prebuilt/ (noirapi
 * prebuild: config, routes, ACL, translations, compiled templates), whichever of them the app has. The installer
 * ships it next to php\, and the shell starts
 *
 *     php.exe -n -d … -S 127.0.0.1:<port> -t <install dir> <install dir>\app.phar
 *
 * PHP's built-in server runs the archive as its router script (the stub below): no loose PHP, CSS or config file.
 *
 *     php -d phar.readonly=0 build/scripts/build-phar.php <app>/desktop/build/app <app>/desktop/build/app.phar
 *
 * Uncompressed on purpose: the installer is LZMA-compressed already, and phar compression (gzip or bzip2, no zstd)
 * costs on every read. SHA-256 signature: PHP refuses an archive whose bytes changed (phar.require_hash). It is a
 * checksum without a key, so it stops edits, not someone who rebuilds the archive. PHP checks it on every request
 * (~28 ms on Windows, measured; phar.cache_list does not help): the price of the sealed layout, chosen knowingly.
 *
 * From an earlier app's desktop/scripts/build-phar.php (2026-11-27); vendor/ and prebuilt/ are now optional (an app
 * without Composer, e.g. examples/hello).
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
// php -S runs the archive as its router. It is opened by its full path, never by an alias, so every file has one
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

printf("app.phar: %d files, %.1f MB, %.1f s\n", $count, filesize($pharFile) / 1048576, microtime(true) - $started);

<?php

/*
 * Encrypts the app's own PHP in a staged app, for an app that asks for it (desktop.conf, ENCRYPT_SOURCE=1;
 * stage-app.sh runs it last, before app.phar is packed):
 *
 *     php build/scripts/encrypt-source.php <staged app dir> <key file>
 *
 * Every .php file outside vendor/ (whose libraries are public anyway), prebuilt/ included, but the shell's own router.php:
 *
 *     "NSPENC1\n"  12 bytes, random  ChaCha20(key, those 12 bytes; "NSPENC1\n" + the file)
 *
 * with a new random key for every build, written to <key file> as hex: build.sh compiles it into noirapi.dll, which
 * decrypts a file when PHP compiles it (crates/noirapi-php/csrc/sapi.c).
 *
 * **It keeps the code from being read by opening the archive, and no more**: the key is in the installed app, so a
 * person who takes noirapi.dll apart can read the code again. No secret may be in it, encrypted or not. Not covered:
 * templates (.latte), SQL, neon configs, and what the browser gets. Code that reads its own file as text
 * (file_get_contents(__FILE__)) gets the encrypted bytes.
 *
 * Tests: encrypt-source-test.sh (this script) and crates/noirapi-shell-php/tests/encrypted.rs (the other side).
 *
 * 2026-12-24: created.
 */

declare(strict_types=1);

const MAGIC = "NSPENC1\n";

[$app, $keyFile] = [rtrim($argv[1] ?? '', '/'), $argv[2] ?? ''];
if ($app === '' || $keyFile === '' || ! is_dir($app)) {
    fail('usage: encrypt-source.php <staged app dir> <key file>');
}
extension_loaded('openssl') || fail('PHP needs its openssl extension');

$key = random_bytes(32);
$count = 0;
$files = new RecursiveIteratorIterator(new RecursiveDirectoryIterator($app, FilesystemIterator::SKIP_DOTS));
foreach ($files as $file) {
    $path = substr($file->getPathname(), strlen($app) + 1);
    if (! $file->isFile() || strtolower($file->getExtension()) !== 'php' || str_starts_with($path, 'vendor/') || $path === 'htdocs/router.php') {
        continue;
    }
    ! $file->isLink() || fail("$path is a link");
    $code = file_get_contents($file->getPathname());
    is_string($code) || fail("cannot read $path");
    ! str_starts_with($code, MAGIC) || fail("$path is encrypted already");
    $nonce = random_bytes(12);
    $sealed = MAGIC . $nonce . chacha20(MAGIC . $code, $key, $nonce);
    if (chacha20(substr($sealed, strlen(MAGIC) + 12), $key, $nonce) !== MAGIC . $code) {
        fail("$path does not decrypt to what it was");
    }
    file_put_contents($file->getPathname(), $sealed) === strlen($sealed) || fail("cannot write $path");
    $count++;
}
$count > 0 || fail('the app has no PHP of its own to encrypt');

@unlink($keyFile);
touch($keyFile) && chmod($keyFile, 0600) && file_put_contents($keyFile, bin2hex($key) . "\n") === 65 || fail("cannot write $keyFile");
echo "encrypted: $count PHP files of the app\n";

/** RFC 8439's ChaCha20, block counter from 0 (OpenSSL's IV is the counter, then the nonce). */
function chacha20(string $data, string $key, string $nonce): string
{
    $out = openssl_encrypt($data, 'chacha20', $key, OPENSSL_RAW_DATA, "\0\0\0\0" . $nonce);

    return is_string($out) ? $out : fail('openssl: ' . openssl_error_string());
}

function fail(string $why): never
{
    fwrite(STDERR, "encrypt-source: $why\n");
    exit(1);
}

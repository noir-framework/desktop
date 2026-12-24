<?php

/*
 * The shared router of a noirapi desktop app. build/scripts/stage-app.sh copies it to the staged app's
 * htdocs/router.php; the app.phar stub requires it, and the shell runs the archive for every request with PHP inside
 * its own process (PHP_SAPI 'noirapi-shell'). There is no port and no gate: the window reaches PHP through
 * the shell's custom scheme only.
 *
 * 1. Static files from the archive, with cache headers (PHP sends none by itself, so every page would re-fetch its
 *    CSS and fonts). URLs with ?v= never change: a year. The rest: a week, revalidated with Last-Modified. Files in a
 *    phar have no time (filemtime() is 0): the prebuild's stands in.
 * 2. The app's own rules, from htdocs/router.app.php when the app has one (returns an array):
 *        'spa' => ['/admin/' => 'admin/index.html']   a path prefix whose unknown paths get that file (an SPA's
 *                                                     history fallback, as nginx's try_files does on a server)
 * 3. Everything else goes to index.php, the app. The shell logs every request (logs\php.log).
 *
 * History: CHANGES 2026-12-24: X-Content-Type-Options on the static files: a file is only ever what its type says.
 * CHANGES 2026-11-28: the php -S gate (NOIRAPI_DESKTOP_TOKEN, cookie noirapi_desktop) and the
 * php -S log line are gone with php -S.
 */

declare(strict_types=1);

const STATIC_TYPES = [
    'css'   => 'text/css; charset=UTF-8',
    'js'    => 'text/javascript; charset=UTF-8',
    'mjs'   => 'text/javascript; charset=UTF-8',
    'json'  => 'application/json',
    'map'   => 'application/json',
    'html'  => 'text/html; charset=UTF-8',
    'txt'   => 'text/plain; charset=UTF-8',
    'woff2' => 'font/woff2',
    'woff'  => 'font/woff',
    'ttf'   => 'font/ttf',
    'svg'   => 'image/svg+xml',
    'png'   => 'image/png',
    'jpg'   => 'image/jpeg',
    'gif'   => 'image/gif',
    'ico'   => 'image/x-icon',
    'webp'  => 'image/webp',
];

$path = parse_url((string) ($_SERVER['REQUEST_URI'] ?? '/'), PHP_URL_PATH);
$path = is_string($path) ? rawurldecode($path) : '/';

/** The time of the prebuild (prebuilt/manifest.php), for files whose own time is unknown. */
function built(): int
{
    $file = dirname(__DIR__) . '/prebuilt/manifest.php';
    $manifest = is_file($file) ? include $file : null;

    return is_array($manifest) ? (int) strtotime((string) ($manifest['built'] ?? '')) : 0;
}

function serve(string $file): bool
{
    $type = STATIC_TYPES[strtolower(pathinfo($file, PATHINFO_EXTENSION))] ?? null;
    if ($type === null || ! is_file($file)) {
        return false;
    }

    $modified = (int) filemtime($file) ?: built();
    header('Content-Type: ' . $type);
    header('X-Content-Type-Options: nosniff');
    header('Last-Modified: ' . gmdate('D, d M Y H:i:s', $modified) . ' GMT');
    header('Cache-Control: ' . (isset($_GET['v']) ? 'public, max-age=31536000, immutable' : 'public, max-age=604800'));
    $since = strtotime((string) ($_SERVER['HTTP_IF_MODIFIED_SINCE'] ?? ''));
    if ($since !== false && $modified > 0 && $since >= $modified) {
        http_response_code(304);

        return true;
    }

    header('Content-Length: ' . filesize($file));
    readfile($file);

    return true;
}

// 1. static files; no .. and no PHP: index.php is the only script that runs
if (! str_contains($path, '..') && serve(__DIR__ . $path)) {
    return true;
}

// 2. the app's rules
$rules = is_file(__DIR__ . '/router.app.php') ? include __DIR__ . '/router.app.php' : [];
foreach ((is_array($rules) ? $rules['spa'] ?? [] : []) as $prefix => $shell) {
    if (is_string($prefix) && is_string($shell) && str_starts_with($path, $prefix) && serve(__DIR__ . '/' . $shell)) {
        return true;
    }
}

// 3. the app; noirapi's Kernel serves only when it is index.php that runs
$_SERVER['SCRIPT_NAME'] = '/index.php';
$_SERVER['PHP_SELF'] = '/index.php';

require __DIR__ . '/index.php';

return true;

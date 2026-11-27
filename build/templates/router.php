<?php

/*
 * The shared router of a noirapi desktop app, for PHP's built-in server. build/scripts/stage-app.sh copies it to the
 * staged app's htdocs/router.php; the app.phar stub requires it:
 *
 *     php.exe -n -d … -S 127.0.0.1:<port> -t <install dir> <install dir>\app.phar
 *
 * 1. The gate. The shell starts PHP with NOIRAPI_DESKTOP_TOKEN and opens its window on /__desktop/login?token=…;
 *    that request turns the token into a cookie, and every other request without the cookie gets 403. Other
 *    programs on the PC can reach the port, not the app. Without the env variable (tests of the router, a dev run)
 *    there is no gate.
 * 2. Static files from the archive, with cache headers (php -S sends none, and serves one request at a time on
 *    Windows, so every page re-fetched its CSS and fonts one by one). URLs with ?v= never change: a year. The rest:
 *    a week, revalidated with Last-Modified. Files in a phar have no time (filemtime() is 0): the prebuild's stands in.
 * 3. The app's own rules, from htdocs/router.app.php when the app has one (returns an array):
 *        'spa' => ['/admin/' => 'admin/index.html']   a path prefix whose unknown paths get that file (an SPA's
 *                                                     history fallback, as nginx's try_files does on hosted)
 * 4. Everything else goes to index.php, the app. Nothing returns false, so php -S never serves a file from its
 *    docroot (the install dir) by itself.
 */

declare(strict_types=1);

const GATE_COOKIE = 'noirapi_desktop';
const GATE_LOGIN = '/__desktop/login';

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

// 1. the gate
$token = getenv('NOIRAPI_DESKTOP_TOKEN');
if (is_string($token) && $token !== '') {
    if ($path === GATE_LOGIN) {
        $given = $_GET['token'] ?? null;
        if (is_string($given) && hash_equals($token, $given)) {
            // our own token from the env (equal to the request's, which hash_equals() checked)
            setcookie(GATE_COOKIE, $token, ['path' => '/', 'httponly' => true, 'samesite' => 'Strict']);
            header('Location: /', true, 302);

            return true;
        }

        return forbidden();
    }

    $cookie = $_COOKIE[GATE_COOKIE] ?? null;
    if (! is_string($cookie) || ! hash_equals($token, $cookie)) {
        return forbidden();
    }
}

function forbidden(): bool
{
    http_response_code(403);
    header('Content-Type: text/plain; charset=utf-8');
    echo 'Forbidden';

    return true;
}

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

// 2. static files; no .. and no PHP: index.php is the only script that runs
if (! str_contains($path, '..') && serve(__DIR__ . $path)) {
    return true;
}

// 3. the app's rules
$rules = is_file(__DIR__ . '/router.app.php') ? include __DIR__ . '/router.app.php' : [];
foreach ((is_array($rules) ? $rules['spa'] ?? [] : []) as $prefix => $shell) {
    if (is_string($prefix) && is_string($shell) && str_starts_with($path, $prefix) && serve(__DIR__ . '/' . $shell)) {
        return true;
    }
}

// one line per app request in php-server.log: status, method, path, wall time, peak memory
$started = microtime(true);
register_shutdown_function(static function () use ($started): void {
    file_put_contents('php://stderr', sprintf(
        "[%s] %d %s %s %.1f ms, peak %.1f MB\n",
        date('H:i:s'),
        http_response_code() ?: 200,
        (string) ($_SERVER['REQUEST_METHOD'] ?? '-'),
        (string) ($_SERVER['REQUEST_URI'] ?? '-'),
        (microtime(true) - $started) * 1000,
        memory_get_peak_usage() / 1048576,
    ));
});

// 4. the app; noirapi's Kernel serves only when it is index.php that runs
$_SERVER['SCRIPT_NAME'] = '/index.php';
$_SERVER['PHP_SELF'] = '/index.php';

require __DIR__ . '/index.php';

return true;

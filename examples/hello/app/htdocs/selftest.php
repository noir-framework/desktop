<?php

/*
 * The window's self-test (CI: .github/workflows/macos.yml), only when the app was started with NOIRAPI_SELFTEST=1
 * or 2 (index.php). The page's own JavaScript tries what apps do in the window, and each result is a line in
 * <NOIRAPI_DATA>/selftest.log (PASS, FAIL or INFO, then the check's name):
 *
 * - phase 1: a session; a remember-me cookie and localStorage; an upload (FormData, multipart); a form POST with a 303;
 *   a file PHP hands to the shell (X-Noirapi-File), whole and a Range; https from PHP (PHP's own streams, then curl);
 *   SQLite; the extensions at work (when the build has them); a web page, which must open outside; an attachment,
 *   which the webview must save to ~/Downloads (CI checks the file)
 * - phase 2, after a restart: the remember-me cookie, localStorage and the SQLite rows must still be there
 * - files from disk (the test driver puts them in #picked and #form-file, e.g. DevTools' DOM.setFileInputFiles, then
 *   calls selftestPicked()): sent by fetch, by XHR and by a plain form, each checked by SHA-256 in the page against
 *   PHP's of the saved upload. A picked file is not built in memory, and that matters: WebView2 lost the bytes of
 *   picked files (Windows, the shell's UPLOAD_SCRIPT) while in-memory ones arrived whole.
 *
 * - phase 3, the close tests (.github/scripts/close-tests.ps1): the page runs no checks; the driver opens a document
 *   window (/selftest/document) or starts a long request (/selftest/sleep) over DevTools, then closes the window
 *
 * Each phase ends with "DONE <phase>".
 */

declare(strict_types=1);

$base = rtrim((string) getenv('NOIRAPI_DATA'), '/');
$phase = (int) getenv('NOIRAPI_SELFTEST');
$log = "$base/selftest.log";
$tokenFile = "$base/data/selftest-token";
$path = (string) parse_url((string) ($_SERVER['REQUEST_URI'] ?? '/'), PHP_URL_PATH);
session_save_path("$base/temp");

/** @param array<string, mixed> $body */
function answer(array $body): never
{
    header('Content-Type: application/json');
    echo json_encode($body, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
    exit;
}

/** @return array<string, array{bool, string}> what each extension of this build does, when it has it */
function extensions(string $temp): array
{
    $checks = [
        'mbstring'  => static fn () => mb_strtoupper('äöü') === 'ÄÖÜ',
        'intl'      => static fn () => new NumberFormatter('de_DE', NumberFormatter::DECIMAL)->format(1234.5) === '1.234,5',
        'gd'        => static function (): bool {
            $image = imagecreatetruecolor(10, 10);
            ob_start();
            imagepng($image);

            return str_starts_with((string) ob_get_clean(), "\x89PNG");
        },
        'fileinfo'  => static function (): array {
            // a 1x1 PNG
            $png = base64_decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==');
            $type = new finfo(FILEINFO_MIME_TYPE)->buffer($png);

            return [$type === 'image/png', (string) $type];
        },
        'zip'       => static function () use ($temp): bool {
            $file = "$temp/selftest.zip";
            $zip = new ZipArchive();
            $zip->open($file, ZipArchive::CREATE | ZipArchive::OVERWRITE);
            $zip->addFromString('a.txt', 'hello');
            $zip->close();
            $zip->open($file);
            $ok = $zip->getFromName('a.txt') === 'hello';
            $zip->close();
            unlink($file);

            return $ok;
        },
        'sodium'    => static function (): bool {
            $pair = sodium_crypto_sign_keypair();
            $signed = sodium_crypto_sign_detached('lease', sodium_crypto_sign_secretkey($pair));

            return sodium_crypto_sign_verify_detached($signed, 'lease', sodium_crypto_sign_publickey($pair));
        },
        'openssl'   => static fn () => openssl_digest('abc', 'sha256') === 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
        'gmp'       => static fn () => gmp_strval(gmp_pow(2, 100)) === '1267650600228229401496703205376',
        'pdo_sqlite' => static fn () => new PDO('sqlite::memory:')->query('SELECT sqlite_version()')->fetchColumn() !== false,
        'sqlite3'   => static fn () => new SQLite3(':memory:')->querySingle('SELECT 1 + 1') === 2,
        'xsl'       => static function (): bool {
            $xsl = new DOMDocument();
            $xsl->loadXML('<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:output method="text"/><xsl:template match="/">ok:<xsl:value-of select="a"/></xsl:template></xsl:stylesheet>');
            $processor = new XSLTProcessor();
            $processor->importStylesheet($xsl);
            $doc = new DOMDocument();
            $doc->loadXML('<a>1</a>');

            return $processor->transformToXml($doc) === 'ok:1';
        },
        'soap'      => static fn () => class_exists(SoapClient::class),
        'curl'      => static fn () => (curl_version()['ssl_version'] ?? '') !== '',
        'exif'      => static fn () => function_exists('exif_read_data'),
        'sockets'   => static fn () => socket_create(AF_INET, SOCK_STREAM, SOL_TCP) !== false,
        'mysqli'    => static fn () => class_exists(mysqli::class),
        'pdo_mysql' => static fn () => in_array('mysql', PDO::getAvailableDrivers(), true),
    ];
    $results = [];
    foreach ($checks as $name => $check) {
        if (! extension_loaded($name)) {
            continue;
        }
        try {
            $result = $check();
            $results[$name] = is_array($result) ? [(bool) $result[0], (string) $result[1]] : [(bool) $result, ''];
        } catch (Throwable $e) {
            $results[$name] = [false, $e->getMessage()];
        }
    }
    // every app gets sodium, whatever its desktop.conf lists (build/scripts/extensions.sh)
    if (! extension_loaded('sodium')) {
        $results['sodium'] = [false, 'not loaded: the build adds it to every app'];
    }

    return $results;
}

switch ($path) {
    case '/selftest/report':
        $result = json_decode((string) file_get_contents('php://input'), true);
        $ok = is_array($result) && array_key_exists('ok', $result) ? $result['ok'] : false;
        $status = match (true) { $ok === true => 'PASS', $ok === null => 'INFO', default => 'FAIL' };
        $line = trim($status . ' ' . ($result['name'] ?? '?') . ' ' . ($result['detail'] ?? ''));
        file_put_contents($log, $line . "\n", FILE_APPEND | LOCK_EX);
        answer(['ok' => true]);

    case '/selftest/done':
        file_put_contents($log, "DONE $phase\n", FILE_APPEND | LOCK_EX);
        answer(['ok' => true]);

    case '/selftest/session-set':
        session_start();
        $_SESSION['n'] = (string) ($_GET['n'] ?? '');
        answer(['ok' => true]);

    case '/selftest/session-get':
        session_start();
        answer(['n' => $_SESSION['n'] ?? null]);

    case '/selftest/remember':
        setcookie('st_remember', (string) file_get_contents($tokenFile), [
            'expires'  => time() + 30 * 86400,
            'path'     => '/',
            'httponly' => true,
            'samesite' => 'Lax',
        ]);
        answer(['ok' => true]);

    case '/selftest/remember-check':
        answer(['ok' => ($_COOKIE['st_remember'] ?? null) === file_get_contents($tokenFile)]);

    case '/selftest/upload':
        $file = $_FILES['file'] ?? [];
        $tmp = (string) ($file['tmp_name'] ?? '');
        $sha256 = is_uploaded_file($tmp) ? hash_file('sha256', $tmp) : '';
        answer([
            'ok'     => ($file['error'] ?? -1) === UPLOAD_ERR_OK && ($file['name'] ?? '') === 'report.pdf'
                && (int) ($file['size'] ?? -1) === (int) ($_POST['size'] ?? -2)
                && $sha256 === ($_POST['sha256'] ?? '')
                && str_starts_with((string) realpath($tmp), (string) realpath("$base/temp")),
            'size'   => $file['size'] ?? null,
            'sha256' => $sha256,
            'error'  => $file['error'] ?? null,
            'in_temp' => str_starts_with((string) realpath($tmp), (string) realpath("$base/temp")),
        ]);

    case '/selftest/picked':
        $files = [];
        foreach ($_FILES['f'] ?? [] as $key => $values) {
            foreach ((array) $values as $i => $value) {
                $files[$i][$key] = $value;
            }
        }
        answer(array_map(static fn (array $f) => [
            'name'   => $f['name'],
            'size'   => $f['size'],
            'error'  => $f['error'],
            'sha256' => is_uploaded_file($f['tmp_name']) ? hash_file('sha256', $f['tmp_name']) : null,
        ], array_values($files)));

    case '/selftest/picked-form':
        // a plain form, sent by the browser itself: the result goes to the log here
        $file = $_FILES['f'] ?? [];
        $tmp = (string) ($file['tmp_name'] ?? '');
        $sha256 = is_uploaded_file($tmp) ? hash_file('sha256', $tmp) : '';
        $ok = ($file['error'] ?? -1) === UPLOAD_ERR_OK && $sha256 !== '' && $sha256 === ($_POST['sha256'] ?? '');
        $line = sprintf("%s upload of a file from disk: a plain form, SHA-256 %d bytes, %s (page: %s)\n",
            $ok ? 'PASS' : 'FAIL', (int) ($file['size'] ?? 0), $sha256, (string) ($_POST['sha256'] ?? ''));
        file_put_contents($log, $line, FILE_APPEND | LOCK_EX);
        http_response_code(303);
        header('Location: /selftest/form-done');
        exit;

    case '/selftest/form-done':
        echo '<!doctype html><title>Self-test</title><p id="form-done">the form was sent</p>';
        exit;

    case '/selftest/form':
        http_response_code(303);
        header('Location: /selftest/after?a=' . rawurlencode((string) ($_POST['a'] ?? '')));
        exit;

    case '/selftest/after':
        answer(['a' => $_GET['a'] ?? null, 'method' => $_SERVER['REQUEST_METHOD']]);

    case '/selftest/file':
        $file = "$base/data/selftest.bin";
        if (! is_file($file)) {
            $chunk = implode('', array_map('chr', range(0, 250)));
            file_put_contents($file, substr(str_repeat($chunk, intdiv(1048576, 251) + 1), 0, 1048576));
        }
        header('Content-Type: application/octet-stream');
        header('X-Noirapi-File: ' . $file);
        exit;

    case '/selftest/attachment':
        $file = "$base/temp/selftest-download.txt";
        file_put_contents($file, 'selftest ' . file_get_contents($tokenFile) . "\n");
        header('Content-Type: application/octet-stream');
        header('Content-Disposition: attachment; filename="selftest-download.txt"');
        header('X-Noirapi-File: ' . $file);
        exit;

    case '/selftest/dns':
        $ip = gethostbyname('www.php.net');
        answer(['ok' => $ip !== 'www.php.net', 'ip' => $ip]);

    case '/selftest/tcp':
        $socket = @fsockopen('www.php.net', 80, $code, $message, 20);
        answer(['ok' => $socket !== false, 'error' => $socket === false ? "$code $message" : '']);

    case '/selftest/http-stream':
        $context = stream_context_create(['http' => ['method' => 'HEAD', 'timeout' => 20, 'follow_location' => 0]]);
        $stream = @file_get_contents('http://www.php.net/', false, $context);
        $status = $http_response_header[0] ?? (error_get_last()['message'] ?? 'failed');
        answer(['ok' => str_contains($status, 'HTTP/'), 'status' => $status]);

    case '/selftest/https-stream':
        $context = stream_context_create(['http' => ['method' => 'HEAD', 'timeout' => 20]]);
        $stream = @file_get_contents('https://www.php.net/', false, $context);
        $status = $stream === false ? (error_get_last()['message'] ?? 'failed') : ($http_response_header[0] ?? '');
        answer(['ok' => str_contains($status, ' 200'), 'status' => $status, 'cafile' => ini_get('openssl.cafile')]);

    case '/selftest/https-curl':
        if (! extension_loaded('curl')) {
            answer(['ok' => null, 'detail' => 'no curl in this build']);
        }
        $curl = curl_init('https://www.php.net/');
        curl_setopt_array($curl, [CURLOPT_NOBODY => true, CURLOPT_TIMEOUT => 20, CURLOPT_RETURNTRANSFER => true]);
        curl_exec($curl);
        $code = (int) curl_getinfo($curl, CURLINFO_RESPONSE_CODE);
        answer([
            'ok'     => $code >= 200 && $code < 400,
            'code'   => $code,
            'error'  => curl_error($curl),
            'ssl'    => curl_version()['ssl_version'] ?? '',
            'cainfo' => ini_get('curl.cainfo'),
        ]);

    case '/selftest/sqlite':
        if (! extension_loaded('pdo_sqlite')) {
            answer(['ok' => null, 'detail' => 'no pdo_sqlite in this build']);
        }
        $db = new PDO("sqlite:$base/data/selftest.sqlite");
        $db->exec('CREATE TABLE IF NOT EXISTS runs (phase INTEGER NOT NULL)');
        $db->prepare('INSERT INTO runs (phase) VALUES (?)')->execute([$phase]);
        $first = (int) $db->query('SELECT COUNT(*) FROM runs WHERE phase = 1')->fetchColumn();
        answer(['ok' => $first >= 1, 'phase 1 rows' => $first]);

    case '/selftest/extensions':
        answer(extensions("$base/temp"));

    // what the shell told PHP about the build: NOIRAPI_RELEASE=1 in release builds only (CI checks it per build)
    case '/selftest/build':
        $release = getenv('NOIRAPI_RELEASE');
        answer(['release' => $release === false ? 'unset' : $release]);

    // a request still running when the window closes (phase 3)
    case '/selftest/sleep':
        sleep(min(120, max(1, (int) ($_GET['s'] ?? 60))));
        answer(['slept' => true]);

    // a page for a document window (phase 3): its title tells the window apart
    case '/selftest/document':
        echo '<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Selftest document</title></head>'
            . '<body><h1>A document</h1></body></html>';
        exit;
}

// the page (the shell's warm-up renders it too): the token is made once, in a fresh data folder (CI empties it)
if (! is_file($tokenFile)) {
    file_put_contents($tokenFile, bin2hex(random_bytes(8)));
}
$token = (string) file_get_contents($tokenFile);
?>
<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Self-test</title><link rel="stylesheet" href="/style.css?v=1"></head>
<body>
<h1>Self-test, phase <?= $phase ?></h1>
<p><input type="file" id="picked" multiple></p>
<form id="picked-form" method="post" action="/selftest/picked-form" enctype="multipart/form-data">
    <input type="file" id="form-file" name="f"><input type="hidden" name="sha256" id="form-sha256">
</form>
<table id="out"></table>
<script>
const phase = <?= $phase ?>;
const token = <?= json_encode($token) ?>;

async function report(name, ok, detail = '') {
    const row = document.getElementById('out').insertRow();
    row.insertCell().textContent = ok === null ? 'INFO' : ok ? 'PASS' : 'FAIL';
    row.insertCell().textContent = name + (detail ? ' — ' + detail : '');
    await fetch('/selftest/report', {method: 'POST', body: JSON.stringify({name, ok, detail})});
}

async function check(name, test) {
    try {
        const result = await test();
        await report(name, result.ok, JSON.stringify(result));
    } catch (e) {
        await report(name, false, String(e));
    }
}

const json = async (url, options) => (await fetch(url, options)).json();
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

// SHA-256 of a Blob or File, hex (WebCrypto: the window's page is a secure context, loopback or *.localhost)
async function sha256(blob) {
    const digest = await crypto.subtle.digest('SHA-256', await blob.arrayBuffer());
    return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, '0')).join('');
}

// files from disk in #picked and #form-file (the test driver sets them): uploaded three ways, SHA-256 on both sides
window.selftestPicked = async () => {
    await sleep(500); // the shell's copies of picked files (Windows: UPLOAD_SCRIPT) are made on change
    const files = [...document.getElementById('picked').files];
    if (files.length === 0) {
        await report('upload of a file from disk', false, 'no file in #picked');
        return;
    }
    const want = await Promise.all(files.map(sha256));
    const compare = (name, got) => report(name, got.length === files.length
        && got.every((one, i) => one.error === 0 && one.size === files[i].size && one.sha256 === want[i]),
        got.map((one) => `${one.name}: ${one.size} bytes, ${one.sha256}`).join('; ') + ` (page: ${want.join(', ')})`);
    const form = () => {
        const made = new FormData();
        files.forEach((file) => made.append('f[]', file, file.name));
        return made;
    };
    try {
        await compare('upload of a file from disk: fetch + FormData, SHA-256', await json('/selftest/picked', {method: 'POST', body: form()}));
        const xhr = new XMLHttpRequest();
        const sent = new Promise((resolve) => xhr.addEventListener('loadend', resolve));
        xhr.open('POST', '/selftest/picked');
        xhr.send(form());
        await sent;
        await compare('upload of a file from disk: XHR + FormData, SHA-256', JSON.parse(xhr.responseText || '[]'));
    } catch (e) {
        await report('upload of a file from disk', false, String(e));
    }
    // last: a plain form navigates away; PHP logs its result
    const formFile = document.getElementById('form-file').files[0];
    if (formFile) {
        document.getElementById('form-sha256').value = await sha256(formFile);
        document.getElementById('picked-form').requestSubmit();
    }
    return 'sent';
};

async function phaseOne() {
    await check('session cookie', async () => {
        const n = String(Math.random()).slice(2);
        await fetch('/selftest/session-set?n=' + n);
        return {ok: (await json('/selftest/session-get')).n === n};
    });
    await check('remember-me cookie set', async () => {
        await fetch('/selftest/remember');
        localStorage.setItem('selftest', token);
        return json('/selftest/remember-check');
    });
    await check('upload built in memory (FormData, 300 KB), SHA-256', async () => {
        const bytes = new Uint8Array(300000).map((_, i) => (i * 7) & 255);
        const form = new FormData();
        form.append('file', new Blob([bytes], {type: 'application/pdf'}), 'report.pdf');
        form.append('size', String(bytes.length));
        form.append('sha256', await sha256(new Blob([bytes])));
        return json('/selftest/upload', {method: 'POST', body: form});
    });
    await check('form POST, 303 redirect', async () => {
        const response = await fetch('/selftest/form', {method: 'POST', body: new URLSearchParams({a: 'ä 1&2'})});
        const body = await response.json();
        return {
            ok: response.redirected && new URL(response.url).pathname === '/selftest/after' && body.a === 'ä 1&2'
                && body.method === 'GET',
            status: response.status,
        };
    });
    await check('file from PHP (X-Noirapi-File): whole 1 MB and a Range', async () => {
        const whole = new Uint8Array(await (await fetch('/selftest/file')).arrayBuffer());
        const response = await fetch('/selftest/file', {headers: {Range: 'bytes=1000-1999'}});
        const part = new Uint8Array(await response.arrayBuffer());
        return {
            ok: whole.length === 1048576 && whole.every((b, i) => b === i % 251) && response.status === 206
                && part.length === 1000 && part.every((b, i) => b === (1000 + i) % 251),
            whole: whole.length,
            status: response.status,
            part: part.length,
        };
    });
    await report('build: NOIRAPI_RELEASE=' + (await json('/selftest/build')).release, null);
    await check('SQLite', () => json('/selftest/sqlite'));
    for (const [name, [ok, detail]] of Object.entries(await json('/selftest/extensions'))) {
        await report('extension ' + name, ok, detail);
    }
    await check('DNS from PHP', () => json('/selftest/dns'));
    await check('TCP from PHP', () => json('/selftest/tcp'));
    await check('http from PHP: streams', () => json('/selftest/http-stream'));
    await check('https from PHP: streams (openssl)', () => json('/selftest/https-stream'));
    await check('https from PHP: curl', () => json('/selftest/https-curl'));
    // an attachment: the webview saves it (CI checks ~/Downloads)
    const link = document.createElement('a');
    link.href = '/selftest/attachment';
    document.body.append(link);
    link.click();
    await sleep(3000);
    await report('attachment link, the window stays', location.pathname === '/');
    // last, as the browser may then cover this window and WebKit pauses a hidden page's timers: a web page must go to
    // the browser (CI sees it open) while this page stays
    location.assign('https://example.com/');
    await sleep(1500);
    await report('web page link, the window stays', location.pathname === '/');
}

async function phaseTwo() {
    await check('remember-me cookie after a restart', () => json('/selftest/remember-check'));
    await report('localStorage after a restart', localStorage.getItem('selftest') === token);
    const session = (await json('/selftest/session-get')).n;
    await report('session cookie after a restart', null, session ? 'kept' : 'gone');
    await check('SQLite rows after a restart', () => json('/selftest/sqlite'));
}

(async () => {
    try {
        if (phase === 1) {
            await phaseOne();
        } else if (phase === 2) {
            await phaseTwo();
        }
    } catch (e) {
        await report('self-test', false, String(e));
    }
    await fetch('/selftest/done');
})();
</script>
</body>
</html>

<?php

/* The example app: one page that shows what the shell gave PHP. */

declare(strict_types=1);

// CI's test of the window (selftest.php): only when the app was started with NOIRAPI_SELFTEST=1, 2 or 3
if (in_array(getenv('NOIRAPI_SELFTEST'), ['1', '2', '3'], true)) {
    require __DIR__ . '/selftest.php';

    return;
}
// CI (windows.yml): PHP ending the process itself in a release build, which has no console. A 16 MB limit makes the
// hard limit 32 MB, and serialize() grows one string past it: PHP writes why to stderr and calls _exit(137).
if (getenv('NOIRAPI_SELFTEST') === 'last-words') {
    ini_set('memory_limit', '16M');
    echo strlen(serialize(array_fill(0, 400, str_repeat('x', 100000))));

    return;
}

// CI (.github/scripts/notify-test.ps1): a page that asks for a notification every 3 s, while the driver minimises the
// window, looks at what Windows got and clicks it: the click opens /clicked
if (getenv('NOIRAPI_SELFTEST') === 'notify') {
    $path = (string) parse_url((string) $_SERVER['REQUEST_URI'], PHP_URL_PATH);
    if ($path === '/notify') {
        header('X-Noirapi-Notify: ' . http_build_query([
            'title' => 'Sync <finished> & done',
            'body'  => "12 new statements\nотчёт",
            'open'  => '/clicked?from=notification',
        ]));

        return;
    }
    echo '<!doctype html><title>Notify</title><h1>', htmlspecialchars($path), '</h1>';
    // the third click finds a page that keeps its place (noirapi:open)
    echo <<<'HTML'
        <script>
        setInterval(() => fetch('/notify'), 3000);
        addEventListener('noirapi:open', (event) => {
            sessionStorage.clicks = Number(sessionStorage.clicks ?? 0) + 1;
            if (sessionStorage.clicks === '3') {
                event.preventDefault();
                fetch('/kept?path=' + encodeURIComponent(event.detail.path));
            }
        });
        </script>
        HTML;

    return;
}

// CI (.github/scripts/single-instance-test.ps1): a request that still runs when the window closes
if (getenv('NOIRAPI_SELFTEST') === 'slow-end') {
    if (str_starts_with((string) $_SERVER['REQUEST_URI'], '/slow')) {
        sleep(20);

        return;
    }
    // not in the warm-up: only a page in the window runs scripts
    echo "<!doctype html><title>Slow end</title><h1>Slow end</h1><script>setInterval(() => fetch('/slow'), 1000);</script>";

    return;
}

// .github/scripts/update-test.ps1: a page that installs an update as soon as it is ready. A file, not the environment:
// the installer starts the new version, without the test's variables
$updateTest = (string) getenv('LOCALAPPDATA') . '/org.noirapi.hello.updatetest/update-test.txt';
if (is_file($updateTest)) {
    if (str_starts_with((string) $_SERVER['REQUEST_URI'], '/saw')) {
        file_put_contents($updateTest, $_SERVER['QUERY_STRING'] . "\n", FILE_APPEND);

        return;
    }
    echo <<<'HTML'
        <!doctype html><title>Update test</title><h1>Update test</h1><p id="state"></p>
        <script>
        const saw = async (update) => {
            document.getElementById('state').textContent = JSON.stringify(update);
            await fetch(`/saw?${update.state} ${update.current} ${update.version}`);
            if (update.state === 'ready') {
                const bare = await fetch('/__noirapi/update/install', { method: 'POST' });
                const answer = await fetch('/__noirapi/update/install', { method: 'POST', headers: { 'X-Noirapi-Update': 'install' } });
                await fetch(`/saw?post ${bare.status} ${answer.status}`).catch(() => {});
            }
        };
        addEventListener('noirapi:update', (event) => saw(event.detail));
        fetch('/__noirapi/update').then((answer) => answer.json()).then(saw);
        </script>
        HTML;

    return;
}

$rows = [
    'PHP'          => PHP_VERSION . (PHP_ZTS ? ' ZTS' : ' NTS') . ' ' . PHP_OS_FAMILY . ', SAPI ' . PHP_SAPI,
    'host'         => (string) ($_SERVER['HTTP_HOST'] ?? ''),
    'CONFIG'       => (string) getenv('CONFIG'),
    'NOIRAPI_DATA' => (string) getenv('NOIRAPI_DATA'),
    'secret'       => strlen((string) getenv('NOIRAPI_SECRET_KEY')) . ' characters',
    'time zone'    => date_default_timezone_get(),
    'php.ini'      => php_ini_loaded_file() ?: 'none',
    'extensions'   => implode(', ', get_loaded_extensions()),
    'request'      => $_SERVER['REQUEST_METHOD'] . ' ' . $_SERVER['REQUEST_URI'],
];
?>
<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Hello</title><link rel="stylesheet" href="/style.css?v=1"></head>
<body>
<h1>Hello from the noirapi desktop shell</h1>
<table>
<?php foreach ($rows as $key => $value): ?>
    <tr><th><?= htmlspecialchars($key) ?></th><td><?= htmlspecialchars($value) ?></td></tr>
<?php endforeach ?>
</table>
</body>
</html>

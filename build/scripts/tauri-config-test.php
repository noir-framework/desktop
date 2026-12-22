<?php

/**
 * Tests tauri-config.php (gate.sh runs them): which of the shell's, the app's and the caller's settings win.
 *
 *   php build/scripts/tauri-config-test.php
 */

declare(strict_types=1);

$failures = 0;

/** The config for an app's tauri.conf.json ($app) and a caller's TAURI_CONFIG ($user), as decoded objects. */
function config(string $app, string $user = ''): stdClass
{
    $file = (string) tempnam(sys_get_temp_dir(), 'tauri-conf');
    file_put_contents($file, $app);
    $env = ['PUBLISHER' => 'Example Ltd', 'COPYRIGHT' => '© Example Ltd', 'USER_TAURI_CONFIG' => $user];
    $process = proc_open([PHP_BINARY, __DIR__ . '/tauri-config.php', $file], [1 => ['pipe', 'w']], $pipes, null, $env);
    $json = is_resource($process) ? (string) stream_get_contents($pipes[1]) : '';
    if (is_resource($process)) {
        proc_close($process);
    }
    unlink($file);
    $config = json_decode($json, false);

    return $config instanceof stdClass ? $config : new stdClass();
}

function same(string $what, mixed $expected, mixed $actual): void
{
    global $failures;
    if (json_encode($expected) !== json_encode($actual)) {
        $failures++;
        fwrite(STDERR, "FAIL $what: expected " . json_encode($expected) . ', got ' . json_encode($actual) . "\n");
    }
}

$plain = '{"productName":"Example","bundle":{}}';
$hooks = '../build/windows/hooks.nsh';

$shell = config($plain)->bundle ?? null;
same('the shell\'s hooks', $hooks, $shell->windows->nsis->installerHooks ?? null);
same('the shell\'s install mode', 'currentUser', $shell->windows->nsis->installMode ?? null);
same('Tauri\'s WebView2 step is off', ['type' => 'skip'], $shell->windows->webviewInstallMode ?? null);
same('the publisher', 'Example Ltd', $shell->publisher ?? null);

$app = config('{"bundle":{"windows":{"nsis":{"languages":["German","English"],"custom":{}}}}}')->bundle->windows->nsis ?? null;
same('the app\'s languages replace the shell\'s', ['German', 'English'], $app->languages ?? null);
same('the app keeps the hooks', $hooks, $app->installerHooks ?? null);
same('an empty object stays one', new stdClass(), $app->custom ?? null);

$user = config($plain, '{"identifier":"org.example.test","bundle":{"windows":{"nsis":{"installMode":"perMachine"}}}}');
same('the caller\'s own key', 'org.example.test', $user->identifier ?? null);
same('the caller\'s nsis key wins', 'perMachine', $user->bundle->windows->nsis->installMode ?? null);
same('and leaves the hooks', $hooks, $user->bundle->windows->nsis->installerHooks ?? null);
same('and the other settings', ['English'], $user->bundle->windows->nsis->languages ?? null);

$removed = get_object_vars(config($plain, '{"bundle":{"copyright":null}}')->bundle ?? new stdClass());
same('a null goes on to Tauri', true, array_key_exists('copyright', $removed) && $removed['copyright'] === null);

if ($failures > 0) {
    exit(1);
}
echo "tauri-config: ok\n";

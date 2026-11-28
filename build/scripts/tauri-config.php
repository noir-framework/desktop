<?php

/**
 * The Tauri config build.sh passes with `cargo tauri build --config` (Tauri merges it over the app's
 * tauri.conf.json): the shell's installer settings, the publisher, and a TAURI_CONFIG of the caller's own.
 *
 *   php tauri-config.php <app's tauri.conf.json>     PUBLISHER, COPYRIGHT and USER_TAURI_CONFIG from the environment
 *
 * Which wins, lowest first:
 * 1. the shell's installer settings (below), the same for every app;
 * 2. the app's own tauri.conf.json, key by key: an app that sets one of them keeps its own;
 * 3. the publisher and copyright (desktop.conf or the environment): never the shell's, never tauri.conf.json's;
 * 4. USER_TAURI_CONFIG: what the person running build.sh gave as TAURI_CONFIG (a test identifier, say).
 *
 * Objects stay objects (`{}` is not turned into `[]`): the app's values are carried over as decoded, not rebuilt.
 */

declare(strict_types=1);

$file = $argv[1] ?? '';
$app = json_decode((string) @file_get_contents($file), false);
if (!$app instanceof stdClass) {
    fwrite(STDERR, "tauri-config.php: cannot read {$file}\n");
    exit(1);
}
$windows = $app->bundle->windows ?? new stdClass();

// the installer every app gets (build/templates/windows/hooks.nsh: the WebView2 check, php\ cleared on update)
$nsis = [
    'installMode' => 'currentUser',
    'languages' => ['English'],
    'displayLanguageSelector' => false,
    'installerHooks' => '../build/windows/hooks.nsh',
];
$config = [
    'bundle' => [
        'windows' => [
            // the hooks install WebView2 when it is missing: Tauri's own step cannot download over HTTPS from a Linux
            // build (Debian's NSISdl) and takes 0.0.0.0 for installed
            'webviewInstallMode' => $windows->webviewInstallMode ?? ['type' => 'skip'],
            'nsis' => (object) array_merge($nsis, (array) ($windows->nsis ?? [])),
        ],
        'publisher' => (string) getenv('PUBLISHER'),
        'copyright' => (string) getenv('COPYRIGHT'),
    ],
];

$user = json_decode((string) getenv('USER_TAURI_CONFIG') ?: '{}', true);
$config = array_replace_recursive($config, is_array($user) ? $user : []);

echo json_encode($config, JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR);

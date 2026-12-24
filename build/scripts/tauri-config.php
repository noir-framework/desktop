<?php

/**
 * The Tauri config build.sh passes with `cargo tauri build --config` (Tauri merges it over the app's
 * tauri.conf.json): the shell's installer settings, the publisher, and a TAURI_CONFIG of the caller's own.
 *
 *   php tauri-config.php <app's tauri.conf.json>     PUBLISHER, COPYRIGHT and USER_TAURI_CONFIG from the environment
 *
 * Which wins, lowest first:
 * 1. the shell's settings (below: the installer's, and no Tauri IPC for any page), the same for every app;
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

$user = json_decode((string) getenv('USER_TAURI_CONFIG') ?: '{}', false);
if (!$user instanceof stdClass) {
    fwrite(STDERR, "tauri-config.php: TAURI_CONFIG is not a JSON object\n");
    exit(1);
}

$config = (object) [
    'app' => (object) [
        'security' => (object) [
            // no page gets Tauri's IPC. The app's own pages count as local to Tauri on Windows, so a capability meant for
            // the loading page (core:default, in src-tauri/capabilities/) was theirs too, and a script injected into
            // one could have used it. Tauri takes every file in capabilities/ while this list is empty, so it names
            // one that allows nothing. An app that needs IPC lists its own capabilities in its tauri.conf.json.
            'capabilities' => ($app->app->security->capabilities ?? []) ?: [(object) [
                'identifier' => 'no-ipc',
                'description' => 'No page needs Tauri.',
                'windows' => [],
                'permissions' => [],
            ]],
        ],
    ],
    'bundle' => (object) [
        'windows' => (object) [
            // the hooks install WebView2 when it is missing: Tauri's own step cannot download over HTTPS from a Linux
            // build (Debian's NSISdl) and takes 0.0.0.0 for installed
            'webviewInstallMode' => $windows->webviewInstallMode ?? (object) ['type' => 'skip'],
            // the installer every app gets (build/templates/windows/hooks.nsh: the WebView2 check, php\ cleared on update)
            'nsis' => merge((object) [
                'installMode' => 'currentUser',
                'languages' => ['English'],
                'displayLanguageSelector' => false,
                'installerHooks' => '../build/windows/hooks.nsh',
            ], $windows->nsis ?? new stdClass()),
        ],
        'publisher' => (string) getenv('PUBLISHER'),
        'copyright' => (string) getenv('COPYRIGHT'),
    ],
];

echo json_encode(merge($config, $user), JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR);

/**
 * $over on top of $base, key by key at every depth, as Tauri merges a config (JSON merge patch): an object is merged,
 * anything else, a list too, replaces what was there. A null stays: Tauri takes the key out.
 */
function merge(stdClass $base, stdClass $over): stdClass
{
    $merged = clone $base;
    foreach (get_object_vars($over) as $key => $value) {
        $key = (string) $key;
        $below = $merged->{$key} ?? null;
        $merged->{$key} = $below instanceof stdClass && $value instanceof stdClass ? merge($below, $value) : $value;
    }

    return $merged;
}

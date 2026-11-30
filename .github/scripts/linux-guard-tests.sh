#!/usr/bin/env bash
# The Linux CI's checks of noirapi-shell's guard.rs: a release build keeps inspectors shut and code from outside the
# system's folders out. Each way in is first shown to work on this runner (a control: gtk-probe.py, a WebKitGTK or a
# plain GTK 3 window; not zenity, which is GTK 4 on Ubuntu 24.04), then tried on the installed app (/usr/bin/hello):
#
#   1. WEBKIT_INSPECTOR_HTTP_SERVER, WEBKIT_INSPECTOR_SERVER, GTK_DEBUG=interactive: removed, so no inspector port and
#      no GTK inspector window; php.log names them
#   2. the user's GTK setting enable-inspector-keybinding, then Ctrl+Shift+D in the app's file picker: no inspector
#   3. LD_PRELOAD: has run in the app by main(), not in WebKit's processes; the app ends ("exit: code from outside …")
#   4. GTK_MODULES: removed, loaded nowhere; the app runs on
#   5. gtk-modules=/path in the user's ~/.config/gtk-3.0/settings.ini: GTK loads it, the app ends
#
#   linux-guard-tests.sh <out dir>     DISPLAY set, a window manager running, the app and the tools installed
set -uo pipefail

OUT=${1:?usage: linux-guard-tests.sh <out dir>}
mkdir -p "$OUT" && OUT=$(cd "$OUT" && pwd) # absolute: the library's path must match what the app reports
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
DATA="$HOME/.local/share/org.noirapi.hello"
LOG="$DATA/logs/php.log"
MARKER_LIB="$OUT/libmarker.so"
SETTINGS="$HOME/.config/gtk-3.0/settings.ini"
mkdir -p "$OUT"
# GTK's settings in a file, for this run's programs alike (no dconf without a desktop session)
export GSETTINGS_BACKEND=keyfile
failed=0
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; failed=1; }
markers() { ls /tmp/marker 2> /dev/null | sed 's/^[0-9]*-//' | sort | uniq | tr '\n' ' '; }
windows_of() { xdotool search --onlyvisible --pid "$1" 2> /dev/null | wc -l; }
listening() { ss -ltn | grep -qE "127\.0\.0\.1:$1 "; }
alive() { kill -0 "$1" 2> /dev/null; }
stop() { kill "$1" 2> /dev/null; wait "$1" 2> /dev/null; }
# the app with the given variables; waits for its first page (or its end): $APP is its pid
start_app() {
    pkill -x hello; sleep 1
    rm -rf "$DATA" /tmp/marker
    env "$@" /usr/bin/hello > "$OUT/app.out" 2>&1 &
    APP=$!
    for _ in $(seq 60); do
        grep -qs ' GET / ' "$LOG" && break
        alive "$APP" || break
        sleep 0.5
    done
    sleep 3
}
shot() { import -window root "$OUT/$1.png" 2> /dev/null || true; }

gcc -shared -fPIC -o "$MARKER_LIB" "$HERE/marker.c" || { echo "FAIL the marker library did not build"; exit 1; }

echo "== 1. inspectors from the environment"
WEBKIT_INSPECTOR_HTTP_SERVER=127.0.0.1:9223 /usr/bin/python3 "$HERE/gtk-probe.py" off > "$OUT/probe.out" 2>&1 &
probe=$!
sleep 8
if listening 9223; then
    pass "control: WEBKIT_INSPECTOR_HTTP_SERVER opens 9223 in a WebKitGTK window with developer extras off"
else
    fail "control: WEBKIT_INSPECTOR_HTTP_SERVER opened no port in WebKitGTK here: the app's check proves nothing"
fi
stop "$probe"
GTK_DEBUG=interactive /usr/bin/python3 "$HERE/gtk-probe.py" plain > /dev/null 2>&1 &
z=$!
sleep 4
if [ "$(windows_of $z)" -ge 2 ]; then pass "control: GTK_DEBUG=interactive opens GTK's inspector (a plain GTK window)"
else fail "control: GTK_DEBUG=interactive opened no inspector in a plain GTK window ($(windows_of $z) windows)"; fi
stop "$z"

start_app WEBKIT_INSPECTOR_HTTP_SERVER=127.0.0.1:9223 WEBKIT_INSPECTOR_SERVER=127.0.0.1:9224 GTK_DEBUG=interactive
shot env
if ! alive "$APP"; then fail "the app ended with the inspector variables"
else
    if listening 9223 || listening 9224; then fail "the app opened an inspector port"; else pass "no inspector port"; fi
    if [ "$(windows_of $APP)" -le 1 ]; then pass "no GTK inspector window"
    else fail "the app has $(windows_of $APP) windows: GTK's inspector?"; fi
    for name in WEBKIT_INSPECTOR_HTTP_SERVER WEBKIT_INSPECTOR_SERVER GTK_DEBUG; do
        grep -qE "a release build ignores .*$name" "$LOG" && pass "php.log: $name ignored" || fail "php.log: no $name"
    done
fi
stop "$APP"

echo "== 2. GTK's inspector keys, the user's GTK setting on"
gsettings set org.gtk.Settings.Debug enable-inspector-keybinding true
# the control: a plain GTK window (a file picker's own widgets may take the keys first, once it remembers a layout)
control=""
for _ in 1 2 3; do
    /usr/bin/python3 "$HERE/gtk-probe.py" plain > /dev/null 2>&1 &
    z=$!
    sleep 3
    before=$(windows_of $z)
    # a click in the window first: the keys reach GTK only once it has the pointer's focus
    w=$(xdotool search --onlyvisible --pid $z | head -1)
    xdotool windowactivate --sync "$w"; xdotool mousemove --window "$w" 30 30; sleep 0.5; xdotool click 1; sleep 0.3
    xdotool key ctrl+shift+d; sleep 3
    [ "$(windows_of $z)" -gt "$before" ] && control=yes
    stop "$z"
    [ -n "$control" ] && break
done
if [ -n "$control" ]; then pass "control: Ctrl+Shift+D opens GTK's inspector in a plain GTK window"
else fail "control: Ctrl+Shift+D opened nothing in a plain GTK window: the app's check proves nothing"; fi

start_app NOIRAPI_SELFTEST=1
# the self-test page itself, not only PHP's warm-up (on a slow machine the window comes seconds after PHP)
for _ in $(seq 120); do grep -qs '^DONE 1' "$DATA/selftest.log" && break; sleep 1; done
main=$(xdotool search --onlyvisible --name '^Noirapi Hello$' | head -1)
# the self-test page's first file input ("Choose Files") opens the picker; Ctrl+Shift+D in it, then Escape: the picker
# closing shows the keys reached it, so no inspector means none opens. Up to three tries.
verdict=""
for _ in 1 2 3; do
    [ -n "$main" ] || break
    xdotool windowactivate --sync "$main"
    xdotool mousemove --window "$main" 80 108; sleep 0.5; xdotool click 1; sleep 3
    picker=$(xdotool search --onlyvisible --name '^Select Files$' | head -1)
    [ -n "$picker" ] || continue
    before=$(windows_of $APP)
    xdotool windowactivate --sync "$picker"; xdotool mousemove --window "$picker" 30 30; sleep 0.5; xdotool click 1
    sleep 0.3; xdotool key ctrl+shift+d; sleep 3
    shot picker
    if [ "$(windows_of $APP)" -gt "$before" ]; then verdict=opened; break; fi
    xdotool key Escape; sleep 2
    if [ -z "$(xdotool search --onlyvisible --name '^Select Files$')" ]; then verdict=shut; break; fi
    xdotool search --onlyvisible --name '^Select Files$' | xargs -r -I{} xdotool windowclose {} 2> /dev/null
done
case "$verdict" in
    shut) pass "Ctrl+Shift+D in the app's file picker opens nothing (the picker took Escape after it)" ;;
    opened) fail "Ctrl+Shift+D opened a window from the app's file picker" ;;
    *) fail "the app's file picker did not open or never took keys: nothing shown" ;;
esac
alive "$APP" && pass "the app runs on after its file picker" || fail "the app ended with its file picker"
gsettings set org.gtk.Settings.Debug enable-inspector-keybinding false
stop "$APP"

echo "== 3. LD_PRELOAD"
start_app LD_PRELOAD="$MARKER_LIB"
seen=$(markers)
case "$seen" in *hello*) pass "control: the preloaded library ran in the app ($seen)" ;;
    *) fail "the preloaded library ran nowhere ($seen): the check proves nothing" ;; esac
case "$seen" in *WebKit*) fail "the preloaded library reached WebKit's processes ($seen)" ;;
    *) pass "the preloaded library stayed out of WebKit's processes" ;; esac
alive "$APP" && fail "the app runs on with foreign code in it" || pass "the app ended"
grep -q "exit: code from outside the system's folders: $MARKER_LIB" "$LOG" && pass "php.log names the library" \
    || fail "php.log does not name the library"
stop "$APP"

echo "== 4. GTK_MODULES"
rm -rf /tmp/marker
GTK_MODULES="$MARKER_LIB" /usr/bin/python3 "$HERE/gtk-probe.py" plain > /dev/null 2>&1 &
z=$!
sleep 3
case "$(markers)" in *python3*) pass "control: GTK_MODULES loads the library into a plain GTK window" ;;
    *) fail "control: GTK_MODULES loaded nothing into a plain GTK window: the check proves nothing" ;; esac
stop "$z"
start_app GTK_MODULES="$MARKER_LIB"
[ -z "$(markers)" ] && pass "GTK_MODULES loaded nothing" || fail "GTK_MODULES loaded the library into $(markers)"
alive "$APP" && pass "the app runs on" || fail "the app ended"
grep -qE "a release build ignores .*GTK_MODULES" "$LOG" && pass "php.log: GTK_MODULES ignored" || fail "php.log: no GTK_MODULES"
stop "$APP"

echo "== 5. gtk-modules in the user's settings.ini"
mkdir -p "$(dirname "$SETTINGS")"
printf '[Settings]\ngtk-modules=%s\n' "$MARKER_LIB" > "$SETTINGS"
rm -rf /tmp/marker
/usr/bin/python3 "$HERE/gtk-probe.py" plain > /dev/null 2>&1 &
z=$!
sleep 3
case "$(markers)" in *python3*) pass "control: settings.ini's gtk-modules loads the library into a plain GTK window" ;;
    *) fail "control: settings.ini loaded nothing into a plain GTK window: the check proves nothing" ;; esac
stop "$z"
start_app
alive "$APP" && fail "the app runs on with the settings.ini module in it" || pass "the app ended"
grep -q "exit: code from outside the system's folders: $MARKER_LIB" "$LOG" && pass "php.log names the module" \
    || fail "php.log does not name the module"
stop "$APP"
rm -f "$SETTINGS"

cp "$LOG" "$OUT/php-guard.log" 2> /dev/null || true
exit $failed

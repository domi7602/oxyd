#!/usr/bin/env bash
# Exercise real CEF accelerators in a disposable X11 session, never on the desktop.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --inside ]]; then
    exec xvfb-run -a -s '-screen 0 1280x900x24' bash tests/desktop.sh --inside
fi
root=$(mktemp -d)
export HOME=$root XDG_RUNTIME_DIR=$root DBUS_SESSION_BUS_ADDRESS=unix:path=$root/none
export GTK_USE_PORTAL=0 OXYD_PROFILE=test
unset WAYLAND_DISPLAY OXYD_HEADLESS OXYD_TOR_PORT OXYD_SESSION_DIR
export OXYD_AGENT_PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
sock=$XDG_RUNTIME_DIR/oxyd/cdp-$OXYD_AGENT_PORT.sock
fixture_port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
python3 - "$fixture_port" <<'PY' &
import http.server, socketserver, sys
routes = {
    "/json/version": b'{"Browser":"fixture"}',
    "/json/list": b"[]",
    "/json/protocol": b"{}",
}
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = routes.get(self.path, b"{}")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *_args):
        pass
socketserver.TCPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
PY
fixture_pid=$!
# Kein Netzzugriff beim Teststart: Platzhalterlisten fuer alle Quellen genuegen der Engine.
mkdir -p "$HOME/.local/share/oxyd/filters"
for name in easylist easyprivacy badware pgl ubo-filters ubo-quick-fixes ubo-privacy ubo-unbreak ubo-filters-general; do
    for _ in $(seq 200); do echo '! offline placeholder'; done >"$HOME/.local/share/oxyd/filters/$name.txt"
done
openbox >"$root/wm" 2>&1 & wm=$!
cleanup(){
    if [[ -n ${pid:-} ]]; then
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
    fi
    kill "$wm" 2>/dev/null || :
    kill "$fixture_pid" 2>/dev/null || :
    wait "$fixture_pid" 2>/dev/null || :
    sleep .4
    rm -rf "$root"
}
trap cleanup EXIT
trap 'echo "Desktop-Test fehlgeschlagen: Zeile $LINENO" >&2; cli list >&2 || true; if [[ -f ${journal:-} ]]; then cat "$journal" >&2; fi; if [[ -f $root/log ]]; then tail -120 "$root/log" >&2; fi' ERR
cli(){ "${OXYD_TEST_CLI:-target/release/oxyd-cli}" --port "$OXYD_AGENT_PORT" "$@"; }
key(){ xdotool key --clearmodifiers "$1"; sleep .5; }
start(){
    bundle=${OXYD_BUNDLE:-$PWD/target/bundle}
    LD_LIBRARY_PATH=$bundle "$bundle/${OXYD_TEST_BINARY:-oxyd.exe}" --ozone-platform=x11 "$@" >>"$root/log" 2>&1 &
    pid=$!
    for _ in {1..60};do
        if cli list 2>/dev/null |grep -q oxyd://home;then sleep .4;return;fi
        sleep .15
    done
    tail "$root/log";exit 1
}
start
[[ $(cli list | wc -l) == 1 ]] # Tab-Leiste, Stern und Lesezeichen sind keine Benutzer-Tabs.
url=http://127.0.0.1:$fixture_port/json
journal=$root/.config/oxyd/test.session.json
cli goto "$url/version"
# Die Omnibox merkt sich besuchte HTTP(S)-Seiten im Profil.
history=$root/.config/oxyd/test.history.json
[[ -f $history ]]
grep -Fq "$url/version" "$history"
key ctrl+l
xdotool type --clearmodifiers "$url/version"
sleep .3
key Down
key Return
[[ $(cli eval 'location.href') == "$url/version" ]]
# Both windows start with an empty star. Add from the second window and
# remove from the first without navigating or reloading it.
bookmarks=$root/.config/oxyd/test.bookmarks.json
first=$(xdotool getactivewindow)
# Der Tabs-Umschalter zeigt Favicons/Zustände, filtert und wechselt Tabs,
# ohne als eigener Tab in der CLI aufzutauchen.
eval "$(xdotool getactivewindow getwindowgeometry --shell)"
key ctrl+t
xdotool mousemove --window "$first" $((WIDTH - 63)) 62 click 1
sleep .4
xdotool type --clearmodifiers json/version
key Return
[[ $(cli --page 'json/version' eval 'document.visibilityState') == visible ]]
[[ $(cli --page Oxyd eval 'document.visibilityState') == hidden ]]
[[ $(cli list | wc -l) == 2 ]]
# Escape und ein Klick außerhalb schließen das Popover jeweils.
xdotool mousemove --window "$first" $((WIDTH - 63)) 62 click 1
sleep .4
[[ $(cli --page 'json/version' eval 'document.hasFocus()') == false ]]
key Escape
[[ $(cli --page 'json/version' eval 'document.hasFocus()') == true ]]
xdotool mousemove --window "$first" $((WIDTH - 63)) 62 click 1
sleep .4
xdotool mousemove --window "$first" 420 320 click 1
sleep .3
[[ $(cli --page 'json/version' eval 'document.hasFocus()') == true ]]
# Zurück zum Start-Tab und den zusätzlichen Tab wieder schließen.
xdotool mousemove --window "$first" $((WIDTH - 63)) 62 click 1
sleep .4
xdotool type --clearmodifiers Oxyd
key Return
[[ $(cli --page Oxyd eval 'document.visibilityState') == visible ]]
key ctrl+w
[[ $(cli list | wc -l) == 1 ]]
key ctrl+n
[[ $(xdotool getactivewindow) != "$first" ]]
key ctrl+l
xdotool type "$url/version"
key Return
key ctrl+d
grep -Fq "$url/version" "$bookmarks"
key alt+F4
[[ $(xdotool getactivewindow) == "$first" ]]
key ctrl+d
[[ $(cat "$bookmarks") == '[]' ]]
cli eval 'window.events=[];for(const e of ["freeze","resume"]) document.addEventListener(e,()=>events.push(e));true'
key ctrl+t
key ctrl+shift+y
key ctrl+Tab
[[ $(cli --page 'json/version' eval 'events.join(",")') == freeze,resume ]]
key ctrl+Tab
key ctrl+l
xdotool type "$url/list"
key Return
grep -Fq "$url/list" "$journal"
key ctrl+w
! grep -Fq "$url/list" "$journal" || exit 1
key ctrl+shift+t
cli list |grep -Fq "$url/list"
# Verschieben per Maus und Tastatur behält den aktiven Browser und seine Seite.
cp "$journal" "$root/order"
eval "$(xdotool getactivewindow getwindowgeometry --shell)"
xdotool mousemove --window "$first" $((WIDTH - 180)) 20 mousedown 1 \
    mousemove --window "$first" $((WIDTH / 2)) 20 mousemove --window "$first" 180 20 mouseup 1
sleep .5
python3 - "$journal" "$url" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    assert json.load(f) == [[0, [sys.argv[2]+'/list', sys.argv[2]+'/version']]]
PY
key ctrl+shift+Next
cmp "$root/order" "$journal"

# Beim Wechsel zum bestehenden Tab über die Omnibox bleibt der DOM-Zustand erhalten.
cli --page 'json/version' eval 'document.title="localhost/LokalerBeleg"; window.marker=123'
key ctrl+l
xdotool type --clearmodifiers localhost/LokalerBeleg
sleep .3
key Down
key Down
key Return
[[ $(cli --page LokalerBeleg eval 'window.marker') == 123 ]]
[[ $(cli --page LokalerBeleg eval 'document.visibilityState') == visible ]]
key ctrl+t
[[ $(cli --page Oxyd eval 'document.querySelector("#quick a").href') == "$url/version" ]]
cli --page Oxyd click --selector '[data-page=workspaces]'
sleep .5
cli --page Arbeitsbereiche fill --selector '#name' 'Lokaler Test' --enter
cli --page Arbeitsbereiche wait --selector '.actions button:first-child'
library=$root/.config/oxyd/test.library.json
[[ $(stat -c %a "$library") == 600 ]]
cli --page Arbeitsbereiche click --selector '.actions button:first-child'
sleep .7
python3 - "$journal" "$url" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    windows = json.load(f)
assert len(windows) == 2 and windows[1] == [0, [sys.argv[2]+'/version', sys.argv[2]+'/list']], windows
PY
key alt+F4
key ctrl+w
cli --page Oxyd click --selector '[data-page=settings]'
sleep .5
cli --page Einstellungen click --selector '#hide_links'
sleep .3
grep -qx hide_links "$root/.config/oxyd/test.conf"
cli --page Einstellungen wait --selector '#search'
cli --page Einstellungen click --selector '#search'
xdotool key --clearmodifiers b
sleep .2
xdotool key --clearmodifiers Return
sleep .3
grep -qx search=brave "$root/.config/oxyd/test.conf"
key ctrl+w
[[ $(cli --page Oxyd eval 'searchBase') == 'https://search.brave.com/search?q=' ]]
[[ $(cli --page Oxyd eval 'document.querySelector("#quick").hidden') == true ]]
key ctrl+w
key ctrl+Tab
key ctrl+n
key ctrl+l
xdotool type "$url/protocol"
key Return
grep -Fq "$url/protocol" "$journal"
cp "$journal" "$root/before-crash"
kill -KILL "$pid"
wait "$pid" 2>/dev/null || :
sleep .6
start
key ctrl+shift+t
pages=$(cli list)
[[ "$pages" == *"$url/version"* && "$pages" == *"$url/list"* ]]
[[ "$pages" == *"$url/protocol"* ]]
cmp "$root/before-crash" "$journal"
key alt+F4
! grep -Fq "$url/protocol" "$journal" || exit 1
# Echte Textauswahl und Kontextmenü; Desktop und CLI müssen denselben Beleg sammeln.
[[ $(cli --page 'json/version' eval 'document.visibilityState') == visible ]]
cli --page 'json/version' eval '(() => {
    const main = document.createElement("main");
    main.style = "position:fixed;inset:0;font:24px/64px sans-serif";
    main.textContent = "Eine eindeutige Testquelle";
    document.body.replaceChildren(main);
    getSelection().selectAllChildren(main);
    return getSelection().toString();
})()'
cli --page 'json/version' evidence --text 'Eine eindeutige Testquelle' --json >"$root/cli-source"
xdotool mousemove --window "$(xdotool getactivewindow)" 50 158 click 3
key End
key Return
cli --page Recherche wait --selector 'blockquote'
python3 - "$library" "$root/cli-source" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    library = json.load(f)
with open(sys.argv[2]) as f:
    cli = json.load(f)
assert 'Lokaler Test' in library['workspaces']
source, = library['sources']
assert 'content_text' not in source
for key in ('schema', 'url', 'quote', 'context', 'content_sha256'):
    assert source[key] == cli[key], key
PY
key ctrl+w
# Sehr schnelle Eingabe direkt nach Strg+L darf das erste Zeichen nicht
# durch die verzögerte Adressauswahl verlieren.
xdotool key --clearmodifiers ctrl+l
xdotool type --clearmodifiers --delay 0 "$url/rapid"
key Return
grep -Fq "$url/rapid" "$journal"
cli goto "$url/version" >/dev/null
# Der native Werbeblocker baut seine Engine auf einem Hintergrundthread.
for _ in {1..100}; do [[ -f $HOME/.local/share/oxyd/filters/status ]] && break; sleep .1; done
[[ -f $HOME/.local/share/oxyd/filters/status ]]
key ctrl+h
cli list |grep -q chrome://history/
key alt+F4
key ctrl+j
cli list |grep -q chrome://downloads/
key alt+F4
key alt+F4
[[ ! -e "$journal" ]]
wait "$pid"; unset pid
history_before=$(sha256sum "$history")
library_before=$(sha256sum "$library")
start --private
[[ $(cli eval 'document.querySelector("[data-page=research]").hidden && !document.querySelector("#quick a")') == true ]]
cli goto "$url/version"
[[ ! -e "$journal" ]]
[[ $(sha256sum "$history") == "$history_before" ]]
[[ $(sha256sum "$library") == "$library_before" ]]
! curl -s --unix-socket "$sock" http://oxyd/json/list | grep -q 'js/background.js'
key alt+F4
wait "$pid"; unset pid
start
# Das Menue baut die Blocker-Eintraege; ein Panic waere hier sichtbar.
eval "$(xdotool getactivewindow getwindowgeometry --shell)"
xdotool mousemove $((X + WIDTH - 45)) $((Y + 61)) click 1
sleep .6
xdotool key Escape
sleep .2
xdotool key --clearmodifiers alt+F4
! grep -q panicked "$root/log"
wait "$pid"; unset pid
echo 'OK: Tabs, Omnibox, Lesezeichen, Arbeitsbereiche, Einstellungen, Recherche, Wiederherstellung, Verlauf, Downloads, Shield und private Isolation'

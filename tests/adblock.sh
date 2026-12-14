#!/usr/bin/env bash
# Proof that Oxyd's native blocker filters in the browser process.
set -uo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --inside ]]; then
    exec xvfb-run -a -s '-screen 0 1280x900x24' bash tests/adblock.sh --inside
fi
root=$(mktemp -d)
bundle=${OXYD_BUNDLE:-$PWD/target/bundle}
export HOME=$root XDG_RUNTIME_DIR=$root GTK_USE_PORTAL=0 OXYD_PROFILE=test
export DBUS_SESSION_BUS_ADDRESS=unix:path=$root/none
unset WAYLAND_DISPLAY OXYD_HEADLESS OXYD_SESSION_DIR
port=19310
export OXYD_AGENT_PORT=$port
filters=$HOME/.local/share/oxyd/filters
mkdir -p "$filters"
# Placeholder lists: large enough that the startup fetch leaves them alone,
# so the test never needs the internet.
for name in easylist easyprivacy badware pgl; do
    yes '! offline placeholder' | head -n 200 >"$filters/$name.txt"
done
cat >"$filters/custom.txt" <<'RULES'
/ad-banner.png
127.0.0.1##.ad-slot
RULES
openbox >/dev/null 2>&1 & wm=$!
cleanup(){
    kill ${pid:-} $wm ${www:-} 2>/dev/null || :
    wait 2>/dev/null || :
    sleep .3
    rm -rf "$root"
}
trap cleanup EXIT
cli(){ target/release/oxyd-cli --port "$port" "$@"; }
menu_blocker(){
    # Normalprofil: vom letzten Menüpunkt sieben aktive Einträge nach oben.
    # Die nachfolgenden Netzwerk-/Datei-Assertions prüfen die tatsächliche Wirkung.
    xdotool mousemove --window "$(xdotool getactivewindow)" 1084 26 click 1
    sleep .3
    xdotool key --clearmodifiers End
    for _ in {1..7}; do xdotool key --clearmodifiers Up; done
    xdotool key --clearmodifiers Return
    sleep 2
}
mkdir "$root/www"
python3 - "$root/www" "$root/hits.log" <<'PY' &
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
log = open(sys.argv[2], 'a', buffering=1)
PNG = bytes.fromhex('89504e470d0a1a0a0000000d4948445200000001000000010806000000' + '1f15c4890000000a49444154789c6360000002000154a24f5f0000000049454e44ae426082')
class H(BaseHTTPRequestHandler):
    def do_GET(self):
        print(self.path, file=log)
        if self.path == '/page.html':
            body = (b'<!doctype html><meta charset=utf-8><body>'
                    b'<div class="ad-slot">Werbung</div>'
                    b'<img id="ctl" src="/control.png">'
                    b'<img id="ad" src="/ad-banner.png">'
                    b'<script>document.getElementById("ad").onerror=()=>window.adBlocked=true</script>')
            self.send_response(200); self.send_header('Content-Type','text/html'); self.send_header('Cache-Control','no-store'); self.end_headers(); self.wfile.write(body)
        else:
            self.send_response(200); self.send_header('Content-Type','image/png'); self.send_header('Cache-Control','no-store'); self.end_headers(); self.wfile.write(PNG)
    def log_message(self, *a): pass
ThreadingHTTPServer(('127.0.0.1', 19311), H).serve_forever()
PY
www=$!
sleep .4
LD_LIBRARY_PATH=$bundle "$bundle/oxyd.exe" --ozone-platform=x11 >>"$root/log" 2>&1 & pid=$!
for i in {1..150}; do [[ -f $filters/status ]] && break; sleep .2; done
[[ -f $filters/status ]] || { echo "FEHLER: Werbeblocker nie bereit"; tail -5 "$root/log"; exit 1; }
echo "Status: $(cat "$filters/status")"
cli goto http://127.0.0.1:19311/page.html >/dev/null 2>&1 || :
sleep 2
echo "Kontrollbild:  $(cli eval 'document.getElementById("ctl").naturalWidth>0')"
echo "Werbeanzeige:  $(cli eval 'window.adBlocked===true')"
echo "kosmetisch:    $(cli eval 'getComputedStyle(document.querySelector(".ad-slot")).display')"
echo "Server sah:    $(tr '\n' ' ' <"$root/hits.log")"
if [[ -n ${OXYD_VERBOSE:-} ]]; then
    echo "--- Browserlog:"
    grep -A1 -E 'oxyd-adblock|panic' "$root/log" | tail -24
fi
grep -q '^/control.png' "$root/hits.log" || { echo "FEHLER: Kontrollbild kam nie an"; exit 1; }
! grep -q '^/ad-banner.png' "$root/hits.log" || { echo "FEHLER: Werbung erreichte den Server"; exit 1; }
[[ $(cli eval 'getComputedStyle(document.querySelector(".ad-slot")).display') == none ]] || { echo "FEHLER: kosmetischer Filter fehlt"; exit 1; }
echo 'OK: Netzwerkfilter, kosmetischer Filter, Serverbeweis'
# Die Ausnahme wirklich ueber das Menue aktivieren. Bei einem Deadlock
# erfolgt kein Reload und die Werbeanfrage bleibt aus.
: >"$root/hits.log"
menu_blocker
grep -q '^127.0.0.1$' "$filters/allow.txt" || { echo "FEHLER: Menue-Ausnahme nicht gespeichert"; exit 1; }
grep -q '^/ad-banner.png' "$root/hits.log" || { echo "FEHLER: Menue-Ausnahme laesst Werbung nicht durch"; exit 1; }
echo 'OK: Seiten-Ausnahme per Menue laesst Werbung wieder durch'
# Die normale Ausnahme bleibt nach einem Neustart erhalten.
kill "$pid" 2>/dev/null || :
wait "$pid" 2>/dev/null || :
: >"$root/hits.log"
LD_LIBRARY_PATH=$bundle "$bundle/oxyd.exe" --ozone-platform=x11 >>"$root/log" 2>&1 & pid=$!
for i in {1..80}; do cli list 2>/dev/null | grep -q 'oxyd://home' && break; sleep .2; done
sleep 3
cli goto http://127.0.0.1:19311/page.html >/dev/null 2>&1 || :
sleep 2
grep -q '^/ad-banner.png' "$root/hits.log" || { echo "FEHLER: Ausnahme wirkt nach Neustart nicht"; exit 1; }
# Ein zweiter Menue-Klick muss den Blocker wieder einschalten koennen.
: >"$root/hits.log"
menu_blocker
! grep -q '^/ad-banner.png' "$root/hits.log" || { echo "FEHLER: Blocker liess sich nicht wieder einschalten"; exit 1; }
[[ $(cli eval 'window.adBlocked===true') == true ]] || { echo "FEHLER: Werbung wurde nach dem Umschalten nicht blockiert"; exit 1; }
! grep -q '^127.0.0.1$' "$filters/allow.txt" || { echo "FEHLER: Ausnahme wurde nicht entfernt"; exit 1; }
echo 'OK: Ausnahme bleibt nach Neustart und ist per Menue umkehrbar'

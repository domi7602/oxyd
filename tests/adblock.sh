#!/usr/bin/env bash
# Proof that Oxyd's native blocker filters in the browser process.
set -uo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --inside ]]; then
    exec xvfb-run -a -s '-screen 0 1280x900x24' bash tests/adblock.sh --inside
fi
root=$(mktemp -d)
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
            self.send_response(200); self.send_header('Content-Type','text/html'); self.end_headers(); self.wfile.write(body)
        else:
            self.send_response(200); self.send_header('Content-Type','image/png'); self.end_headers(); self.wfile.write(PNG)
    def log_message(self, *a): pass
ThreadingHTTPServer(('127.0.0.1', 19311), H).serve_forever()
PY
www=$!
sleep .4
LD_LIBRARY_PATH=$PWD/target/bundle target/bundle/oxyd.exe --ozone-platform=x11 >>"$root/log" 2>&1 & pid=$!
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
# Seiten-Ausnahme: Datei merken, neu starten, Werbung muss wieder laden.
kill "$pid" 2>/dev/null || :
wait "$pid" 2>/dev/null || :
echo "127.0.0.1" >"$filters/allow.txt"
: >"$root/hits.log"
LD_LIBRARY_PATH=$PWD/target/bundle target/bundle/oxyd.exe --ozone-platform=x11 >>"$root/log" 2>&1 & pid=$!
for i in {1..80}; do cli list 2>/dev/null | grep -q 'oxyd://home' && break; sleep .2; done
sleep 3
cli goto http://127.0.0.1:19311/page.html >/dev/null 2>&1 || :
sleep 2
grep -q '^/ad-banner.png' "$root/hits.log" || { echo "FEHLER: Ausnahme wirkt nicht"; exit 1; }
echo 'OK: Seiten-Ausnahme laesst Werbung wieder durch'
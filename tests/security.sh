#!/usr/bin/env bash
# Prueft Sicherheitsgrenzen: Webinhalt erreicht den CDP-Endpunkt nicht,
# interne Aktionen bleiben gesperrt, Zustandsdateien sind privat (0600) und
# CEF-Kinder laufen ohne --no-sandbox mit gesetzter Sandbox-Markierung.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(mktemp -d)
unset OXYD_AGENT_PORT OXYD_AGENT_SOCKET OXYD_SESSION_DIR OXYD_TOR_PORT OXYD_HEADLESS WAYLAND_DISPLAY || true
export HOME=$root XDG_RUNTIME_DIR=$root XDG_CACHE_HOME=$root/.cache GTK_USE_PORTAL=0
export DBUS_SESSION_BUS_ADDRESS=unix:path=$root/none

filters=$HOME/.local/share/oxyd/filters
mkdir -p "$filters"
for name in easylist easyprivacy badware pgl ubo-filters ubo-quick-fixes ubo-privacy ubo-unbreak ubo-filters-general; do
    for _ in $(seq 200); do echo '! offline placeholder'; done >"$filters/$name.txt"
done

web=$root/web
mkdir -p "$web"
printf '<!doctype html><meta charset="utf-8"><title>Security Probe</title><h1>Probe</h1>' >"$web/index.html"
free_port(){ python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'; }
port=$(free_port)
webport=$(free_port)
display=:$((100 + port % 400))
CLI=("${OXYD_TEST_CLI:-target/release/oxyd-cli}")
python3 -m http.server "$webport" --bind 127.0.0.1 --directory "$web" >/dev/null 2>&1 & web_pid=$!
cleanup(){
    trap - EXIT
    "${CLI[@]}" --port "$port" down >/dev/null 2>&1 || true
    kill "$web_pid" 2>/dev/null || true
    wait "$web_pid" 2>/dev/null || true
    rm -rf "$root"
}
trap cleanup EXIT
cli(){ "${CLI[@]}" --port "$port" "$@"; }
cli up --xvfb --display "$display" --profile test --url "http://127.0.0.1:$webport/" >/dev/null
cli wait --selector h1 --timeout-ms 10000 >/dev/null

# 1) Der CDP-Endpunkt ist ein privater Unix-Socket; kein TCP-Port horcht.
sock=$XDG_RUNTIME_DIR/oxyd/cdp-$port.sock
[[ -S $sock ]] || { echo "FEHLER: CDP-Socket fehlt"; exit 1; }
[[ $(stat -c %a "$sock") == 600 ]] || { echo "FEHLER: CDP-Socket hat Modus $(stat -c %a "$sock")"; exit 1; }
[[ $(stat -c %a "$(dirname "$sock")") == 700 ]] || { echo "FEHLER: CDP-Socket-Verzeichnis ist nicht privat"; exit 1; }
python3 - "$port" <<'PY'
import socket, sys
s = socket.socket()
s.settimeout(.2)
assert s.connect_ex(("127.0.0.1", int(sys.argv[1]))) != 0, "TCP-CDP-Port horcht weiterhin"
PY
code=$(curl -s --unix-socket "$sock" -o /dev/null -w '%{http_code}' "http://oxyd/json/new?url=about:blank")
[[ $code == 405 ]] || { echo "FEHLER: GET /json/new lieferte $code statt 405"; exit 1; }

# 2) Webinhalt kann /json nicht lesen und den DevTools-WebSocket nicht oeffnen.
target=$(curl -s --unix-socket "$sock" "http://oxyd/json/list" | python3 -c '
import json, sys
pages = [t for t in json.load(sys.stdin) if t.get("type") == "page" and t.get("title") == "Security Probe"]
assert len(pages) == 1, pages
print(pages[0]["id"])
')
cli eval "window.wsResult='pending';window.fetchResult='pending';const ws=new WebSocket('ws://127.0.0.1:$port/devtools/page/$target');ws.onopen=()=>window.wsResult='open';ws.onerror=()=>window.wsResult='error';ws.onclose=()=>window.wsResult+='+closed';fetch('http://127.0.0.1:$port/json/version').then(r=>r.text()).then(()=>window.fetchResult='readable').catch(()=>window.fetchResult='blocked');true" >/dev/null
result=""
for _ in {1..50}; do
    result=$(cli eval "window.wsResult+'|'+window.fetchResult" 2>/dev/null || true)
    [[ $result == *pending* ]] || break
    sleep .1
done
[[ $result == error*\|blocked ]] || { echo "FEHLER: Webinhalt erreichte CDP: $result"; exit 1; }

# 3) Webseite kann keine interne Aktion ausloesen (kein Key, keine Geste).
before=$(cli eval 'location.href')
cli eval "location.href='oxyd-ui:0000000000000000/go?page=settings';true" >/dev/null
sleep .4
after=$(cli eval 'location.href')
[[ $before == "$after" ]] || { echo "FEHLER: Webseite konnte oxyd-ui: navigieren ($after)"; exit 1; }

# 4) Zustandsdateien sind privat (0600).
history=$HOME/.config/oxyd/test.history.json
for _ in {1..30}; do [[ -f $history ]] && break; sleep .1; done
[[ -f $history ]] || { echo "FEHLER: Verlaufsdatei fehlt"; exit 1; }
[[ $(stat -c %a "$history") == 600 ]] || { echo "FEHLER: Verlaufsdatei hat Modus $(stat -c %a "$history")"; exit 1; }

# 5) Sandbox: kein --no-sandbox, CEF-Kinder tragen NoNewPrivs.
browser=$(cat "$HOME/.cache/oxyd/instances/$port/daemon/browser.pid")
if tr '\0' ' ' <"/proc/$browser/cmdline" | grep -q -- '--no-sandbox'; then
    echo "FEHLER: Browser startet mit --no-sandbox"; exit 1
fi
descendants(){
    local parent=$1 child
    for child in $(pgrep -P "$parent" 2>/dev/null || true); do
        echo "$child"
        descendants "$child"
    done
}
child_count=0
sandboxed=0
for child in $(descendants "$browser"); do
    cmdline=$(tr '\0' ' ' <"/proc/$child/cmdline" 2>/dev/null || true)
    [[ $cmdline == *--type=* ]] || continue
    child_count=$((child_count + 1))
    if [[ $cmdline == *--no-sandbox* ]]; then
        echo "FEHLER: CEF-Kind $child startet mit --no-sandbox"; exit 1
    fi
    if grep -q '^NoNewPrivs:[[:space:]]*1' "/proc/$child/status" 2>/dev/null; then
        sandboxed=$((sandboxed + 1))
    fi
done
[[ $child_count -gt 0 ]] || { echo "FEHLER: Keine CEF-Kinder gefunden"; exit 1; }
[[ $sandboxed -gt 0 ]] || { echo "FEHLER: Kein CEF-Kind mit aktiver Sandbox-Markierung"; exit 1; }

echo "OK: CDP-Isolation, interne Aktionen, private Zustandsdateien und Sandbox-Flags geprueft"

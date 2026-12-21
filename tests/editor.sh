#!/usr/bin/env bash
# Editor-Integration in einer isolierten X11-Sitzung, ohne den Desktop zu berühren.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --inside ]]; then
    exec xvfb-run -a -s '-screen 0 1280x900x24' bash tests/editor.sh --inside
fi
root=$(mktemp -d)
export HOME=$root XDG_RUNTIME_DIR=$root DBUS_SESSION_BUS_ADDRESS=unix:path=$root/none
export GTK_USE_PORTAL=0 OXYD_PROFILE=test
unset WAYLAND_DISPLAY OXYD_HEADLESS OXYD_TOR_PORT OXYD_SESSION_DIR OXYD_AGENT_SOCKET
export OXYD_AGENT_PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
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
    sleep .2
    rm -rf "$root"
}
trap cleanup EXIT
trap 'echo "Editor-Test fehlgeschlagen: Zeile $LINENO" >&2; cli list >&2 || true; if [[ -f $root/log ]]; then tail -120 "$root/log" >&2; fi' ERR
cli(){ "${OXYD_TEST_CLI:-target/release/oxyd-cli}" --port "$OXYD_AGENT_PORT" "$@"; }
editor_cli(){ cli --page "$editor_id" "$@"; }
key(){ xdotool key --clearmodifiers "$1"; sleep .4; }
start(){
    local bundle=${OXYD_BUNDLE:-$PWD/target/bundle}
    LD_LIBRARY_PATH=$bundle "$bundle/${OXYD_TEST_BINARY:-oxyd.exe}" --ozone-platform=x11 "$@" >>"$root/log" 2>&1 &
    pid=$!
    for _ in {1..80}; do
        if editor_id=$(python3 - "$OXYD_AGENT_PORT" 2>/dev/null <<'PY'
import json, os, socket, sys
path = os.path.join(os.environ["XDG_RUNTIME_DIR"], "oxyd", f"cdp-{sys.argv[1]}.sock")
s = socket.socket(socket.AF_UNIX)
s.settimeout(.5)
s.connect(path)
s.sendall(b"GET /json/list HTTP/1.1\r\nHost: oxyd\r\nConnection: close\r\n\r\n")
data = b""
while b"\r\n\r\n" not in data:
    chunk = s.recv(4096)
    if not chunk:
        raise SystemExit(1)
    data += chunk
head, body = data.split(b"\r\n\r\n", 1)
length = None
for line in head.split(b"\r\n"):
    if line.lower().startswith(b"content-length:"):
        length = int(line.split(b":", 1)[1])
while length is not None and len(body) < length:
    body += s.recv(4096)
pages = json.loads(body)
for page in pages:
    if page.get("type") == "page" and "Start.md" in page.get("title", ""):
        print(page["id"])
        break
else:
    raise SystemExit(1)
PY
        ); then
            return
        fi
        sleep .15
    done
    tail -120 "$root/log"
    exit 1
}
stop(){
    if [[ -n ${pid:-} ]]; then
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
        unset pid
    fi
    for _ in {1..50}; do
        if ! cli list >/dev/null 2>&1; then return; fi
        sleep .1
    done
}
wait_for_dialog(){
    local title=$1
    for _ in {1..40}; do
        if dialog=$(xdotool search --name "$title" 2>/dev/null | head -1) && [[ -n $dialog ]]; then
            echo "$dialog"
            return
        fi
        sleep .1
    done
    echo "Dialog nicht erschienen: $title" >&2
    return 1
}
click_dialog_button(){
    local dialog=$1 button=$2
    xdotool windowactivate --sync "$dialog"
    if [[ $button == confirm ]]; then
        # --default-cancel fokussiert „Abbrechen“; Tab erreicht die OK-Schaltfläche.
        xdotool key --clearmodifiers Tab
        sleep .15
    fi
    xdotool key --clearmodifiers Return
    sleep .25
}

wait_for_path(){
    local expected=$1
    for _ in {1..50}; do
        if [[ $(editor_cli eval 'document.querySelector("#path")?.textContent || ""') == "$expected" ]]; then
            return
        fi
        sleep .1
    done
    echo "Editor-Pfad nicht erreicht: $expected (aktuell: $(editor_cli eval 'document.querySelector("#path")?.textContent || ""'))" >&2
    return 1
}

wait_for_content(){
    local expected=$1
    for _ in {1..50}; do
        if [[ $(editor_cli eval 'document.querySelector("#editor")?.value || ""') == "$expected" ]]; then
            return
        fi
        sleep .1
    done
    echo "Editor-Inhalt nicht erreicht: $expected" >&2
    return 1
}

note="$root/Start.md"
printf '# Startdatei\n' >"$note"
start "$note"
editor_cli wait --selector '#editor' --timeout-ms 10000
[[ $(editor_cli eval 'document.querySelector("#editor").value') == *'# Startdatei'* ]]
[[ $(editor_cli eval 'document.querySelector("#path").textContent') == "$note" ]]
stop

start "file://$note"
editor_cli wait --selector '#editor' --timeout-ms 10000
browser_window=$(xdotool getactivewindow)
[[ $(editor_cli eval 'document.querySelector("#editor").value') == *'# Startdatei'* ]]
cli list | grep -Fq 'Oxyd Editor'
# Der Tabs-Menü-Befehl muss den Dateipfad neu öffnen, nicht den Token kopieren.
eval "$(xdotool getwindowgeometry --shell "$browser_window")"
xdotool mousemove --window "$browser_window" $((WIDTH - 63)) 62 click 1
sleep .4
xdotool mousemove --window "$browser_window" $((WIDTH - 351)) 259 click 1
sleep .6
[[ $(cli list | wc -l) == 2 ]]
key ctrl+w
[[ $(cli list | wc -l) == 1 ]]
editor_cli eval 'const e=document.querySelector("#editor");e.value="# Neue Notiz\n\nGespeichert aus Oxyd.";e.dispatchEvent(new Event("input",{bubbles:true}));true'
editor_cli eval 'document.querySelector("#save").click();true'
for _ in {1..60}; do
    if grep -q '# Neue Notiz' "$note"; then break; fi
    sleep .1
done
grep -q '# Neue Notiz' "$note"
grep -q 'Gespeichert aus Oxyd' "$note"
[[ $(editor_cli eval 'document.querySelector("#status").textContent') == Gespeichert ]]
editor_cli eval 'document.querySelector("#preview-toggle").click();true'
[[ $(editor_cli eval 'document.querySelector("#preview h1").textContent') == 'Neue Notiz' ]]
editor_cli eval 'document.querySelector("#preview-toggle").click();true'

text="$root/Notiz.txt"
printf 'Zeile 1\nZeile 2\n' >"$text"
editor_cli goto "file://$text"
editor_cli wait --selector '#editor' --timeout-ms 10000
[[ $(editor_cli eval 'document.querySelector("#editor").value') == *'Zeile 2'* ]]
[[ $(editor_cli eval 'document.querySelector("#kind").textContent') == Text ]]

# CRLF bleibt beim unveränderten Speichern erhalten und ist nicht sofort dirty.
crlf="$root/Windows.txt"
printf 'Zeile 1\r\nZeile 2\r\n' >"$crlf"
editor_cli goto "file://$crlf"
editor_cli wait --selector '#editor' --timeout-ms 10000
[[ $(editor_cli eval 'document.querySelector("#status").textContent') == Gespeichert ]]
[[ $(editor_cli eval 'document.querySelector("#editor").value.includes("\r")') == false ]]
editor_cli eval 'document.querySelector("#save").click();true'
sleep .4
python3 - "$crlf" <<'PY'
import sys
with open(sys.argv[1], "rb") as f:
    assert f.read() == b"Zeile 1\r\nZeile 2\r\n"
PY

# Der Speicherkanal darf auch Inhalte jenseits der URL-Länge zuverlässig übertragen.
large="$root/Gross.md"
printf '# Groß\n' >"$large"
editor_cli goto "file://$large"
editor_cli wait --selector '#editor' --timeout-ms 10000
editor_cli eval '(()=>{const e=document.querySelector("#editor");e.value="x".repeat(2*1024*1024)+"\nÄ😀 & <>\"";e.dispatchEvent(new Event("input",{bubbles:true}));document.querySelector("#save").click();return true})()'
for _ in {1..100}; do
    if [[ $(stat -c %s "$large") -gt 2097152 ]] 2>/dev/null; then break; fi
    sleep .1
done
python3 - "$large" <<'PY'
import sys
with open(sys.argv[1], encoding="utf-8") as f:
    assert f.read() == "x" * (2 * 1024 * 1024) + '\nÄ😀 & <>"'
PY

# Externe Änderungen dürfen nicht stillschweigend überschrieben werden;
# ein bestätigter Reload muss den neuen Dateiinhalt wirklich übernehmen.
conflict="$root/Konflikt.md"
printf 'alt\n' >"$conflict"
editor_cli goto "file://$conflict"
editor_cli wait --selector '#editor' --timeout-ms 10000
printf 'extern\n' >"$conflict"
editor_cli eval '(()=>{const e=document.querySelector("#editor");e.value="neu";e.dispatchEvent(new Event("input",{bubbles:true}));document.querySelector("#save").click();return true})()'
for _ in {1..50}; do
    if [[ $(editor_cli eval 'document.querySelector("#error").textContent') == *'außerhalb von Oxyd'* ]]; then break; fi
    sleep .1
done
[[ $(editor_cli eval 'document.querySelector("#error").textContent') == *'außerhalb von Oxyd'* ]]
[[ $(cat "$conflict") == extern ]]
key F5
dialog=$(wait_for_dialog 'Ungespeicherte Änderungen')
click_dialog_button "$dialog" confirm
editor_cli wait --selector '#editor' --timeout-ms 10000
wait_for_path "$conflict"
[[ $(editor_cli eval 'document.querySelector("#editor").value') == extern ]]
# Auch ein sauberer Reload liest die Datei frisch.
printf 'extern2\n' >"$conflict"
key F5
wait_for_path "$conflict"
wait_for_content extern2
[[ $(editor_cli eval 'document.querySelector("#editor").value') == extern2 ]]

# Auch der native Toolbar-Reload muss ungespeicherte Änderungen schützen.
editor_cli eval '(()=>{const e=document.querySelector("#editor");e.value="toolbar-ungespeichert";e.dispatchEvent(new Event("input",{bubbles:true}));return true})()'
xdotool mousemove --window "$browser_window" 101 62 click 1
dialog=$(wait_for_dialog 'Ungespeicherte Änderungen')
click_dialog_button "$dialog" cancel
sleep .4
[[ $(editor_cli eval 'document.querySelector("#editor").value') == toolbar-ungespeichert ]]
printf 'toolbar-extern\n' >"$conflict"
xdotool mousemove --window "$browser_window" 101 62 click 1
dialog=$(wait_for_dialog 'Ungespeicherte Änderungen')
click_dialog_button "$dialog" confirm
wait_for_content toolbar-extern
[[ $(editor_cli eval 'document.querySelector("#editor").value') == toolbar-extern ]]

# Ungültige Kodierungen dürfen nicht leer überschrieben werden.
bad="$root/Ungueltig.txt"
printf '\377\376' >"$bad"
editor_cli goto "file://$bad"
editor_cli wait --selector '#editor' --timeout-ms 10000
[[ $(editor_cli eval 'document.querySelector("#error").hidden') == false ]]
[[ $(editor_cli eval 'document.querySelector("#editor").readOnly') == true ]]
[[ $(editor_cli eval 'document.querySelector("#save").disabled') == true ]]
[[ $(cat "$bad" | od -An -tx1 | tr -d ' \n') == fffe ]]

editor_cli goto "file://$note"
editor_cli wait --selector '#editor' --timeout-ms 10000
# Ohne Verzögerung: Schließen muss sofort nach der Eingabe nachfragen.
editor_cli eval '(()=>{const e=document.querySelector("#editor");e.value="Nicht gespeichert";e.dispatchEvent(new Event("input",{bubbles:true}));return true})()'
key ctrl+w
dialog=$(wait_for_dialog 'Ungespeicherte Änderungen')
click_dialog_button "$dialog" cancel
sleep .4
[[ $(editor_cli eval '!!document.querySelector("#editor")') == true ]]
[[ $(editor_cli eval 'document.querySelector("#editor").value') == 'Nicht gespeichert' ]]
[[ $(editor_cli eval 'document.querySelector("#status").textContent') == Ungespeichert ]]

# Auch eine Navigation muss sich abbrechen lassen, ohne den Editor zu verlassen.
key ctrl+l
xdotool type --clearmodifiers "file://$text"
key Return
dialog=$(wait_for_dialog 'Ungespeicherte Änderungen')
click_dialog_button "$dialog" cancel
sleep .4
[[ $(editor_cli eval 'document.querySelector("#editor").value') == 'Nicht gespeichert' ]]
[[ $(editor_cli eval 'location.href.startsWith("data:")') == true ]]

# Auch andere Omnibox-Ziele werden vor dem Verlassen bestätigt.
key ctrl+l
xdotool type --clearmodifiers 'about:blank'
key Return
dialog=$(wait_for_dialog 'Ungespeicherte Änderungen')
click_dialog_button "$dialog" cancel
sleep .4
[[ $(editor_cli eval 'document.querySelector("#editor").value') == 'Nicht gespeichert' ]]

# Auch F5/Reload darf ungespeicherte Änderungen nicht stillschweigend verlieren.
key F5
dialog=$(wait_for_dialog 'Ungespeicherte Änderungen')
click_dialog_button "$dialog" cancel
sleep .4
[[ $(editor_cli eval 'document.querySelector("#editor").value') == 'Nicht gespeichert' ]]
xdotool windowfocus "$browser_window"

# Bestätigte Navigationen dürfen keinen zweiten beforeunload-Dialog auslösen.
key ctrl+l
xdotool type --clearmodifiers "file://$text"
key Return
dialog=$(wait_for_dialog 'Ungespeicherte Änderungen')
click_dialog_button "$dialog" confirm
editor_cli wait --selector '#editor' --timeout-ms 10000
wait_for_path "$text"

# Der verlassene Editor bleibt über die Browser-History erreichbar.
xdotool mousemove --window "$browser_window" 22 62 click 1
editor_cli wait --selector '#editor' --timeout-ms 10000
wait_for_path "$note"

echo 'OK: Editor-Startargumente, Markdown/Text, große Inhalte, LadeFehler und Änderungsschutz'

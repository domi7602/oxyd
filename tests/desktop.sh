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
# Kein Netzzugriff beim Teststart: Platzhalterlisten genuegen der Engine.
mkdir -p "$HOME/.local/share/oxyd/filters"
for name in easylist easyprivacy badware pgl; do
    for _ in $(seq 200); do echo '! offline placeholder'; done >"$HOME/.local/share/oxyd/filters/$name.txt"
done
openbox >"$root/wm" 2>&1 & wm=$!
cleanup(){
    if [[ -n ${pid:-} ]]; then
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
    fi
    kill "$wm" 2>/dev/null || :
    sleep .4
    rm -rf "$root"
}
trap cleanup EXIT
cli(){ target/release/oxyd-cli --port "$OXYD_AGENT_PORT" "$@"; }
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
url=http://127.0.0.1:$OXYD_AGENT_PORT/json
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
# Der native Werbeblocker baut seine Engine auf einem Hintergrundthread.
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
start --private
cli goto "$url/version"
[[ ! -e "$journal" ]]
[[ $(sha256sum "$history") == "$history_before" ]]
! curl -s http://127.0.0.1:$OXYD_AGENT_PORT/json/list | grep -q 'js/background.js'
key alt+F4
wait "$pid"; unset pid
start
# Das Menue baut die Blocker-Eintraege; ein Panic waere hier sichtbar.
xdotool mousemove 1171 47 click 1
sleep .6
xdotool key Escape
sleep .2
xdotool key --clearmodifiers alt+F4
! grep -q panicked "$root/log"
wait "$pid"; unset pid
echo 'OK: multi-window bookmarks, freeze/resume, reopen, crash restore, history, downloads, Werbeblocker-Menue, private isolation'

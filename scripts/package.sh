#!/usr/bin/env bash
# Baut ein installierbares .deb aus einem gebauten Browser und einer CEF-Distribution.
#
#   scripts/package.sh --cef ~/.local/share/cef --bin target/release/oxyd --version 0.2.0
#
# Erwartet CEF entweder flach (Linux-Export) oder mit Release/ und Resources/.
# Strippt libcef.so (nur Debug-Symbole), das spart rund zwei Drittel der Groesse.
set -euo pipefail

cef="" bin="" version="0.2.0" out="dist" strip=1
while [[ $# -gt 0 ]]; do
    case $1 in
        --cef) cef=$2; shift 2 ;;
        --bin) bin=$2; shift 2 ;;
        --cli) cli=$2; shift 2 ;;
        --version) version=$2; shift 2 ;;
        --out) out=$2; shift 2 ;;
        --no-strip) strip=0; shift ;;
        *) echo "Unbekannt: $1" >&2; exit 2 ;;
    esac
done
[[ -n $cef && -n $bin ]] || { echo "Nutzung: $0 --cef DIR --bin DATEI [--version X] [--out DIR]" >&2; exit 2; }
[[ -f $bin ]] || { echo "Binary fehlt: $bin" >&2; exit 1; }
cli=${cli:-}

if [[ -d $cef/Release ]]; then
    release=$cef/Release
    resources=$cef/Resources
else
    release=$cef
    resources=$cef
fi
[[ -f $release/libcef.so ]] || { echo "libcef.so fehlt unter $release" >&2; exit 1; }

repo=$(cd "$(dirname "$0")/.." && pwd)
icon=$repo/oxyd/resources/icons/oxyd.svg
[[ -f $icon ]] || { echo "Icon fehlt: $icon" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
pkg=$work/pkg
lib=$pkg/usr/lib/oxyd
mkdir -p "$lib" "$pkg/usr/bin" "$pkg/usr/share/applications" \
         "$pkg/usr/share/icons/hicolor/scalable/apps" "$pkg/usr/share/doc/oxyd" "$pkg/DEBIAN"

# Laufzeitdateien von CEF
for name in libcef.so chrome-sandbox chrome_100_percent.pak chrome_200_percent.pak \
            resources.pak icudtl.dat v8_context_snapshot.bin \
            libvk_swiftshader.so vk_swiftshader_icd.json libvulkan.so.1; do
    [[ -e $release/$name ]] && cp -a "$release/$name" "$lib/"
done
[[ -d $release/locales ]] && cp -a "$release/locales" "$lib/"
for name in resources.pak icudtl.dat; do
    [[ -e $resources/$name && ! -e $lib/$name ]] && cp -a "$resources/$name" "$lib/"
done

install -m 755 "$bin" "$lib/oxyd.exe"
if [[ -n $cli && -f $cli ]]; then
    install -m 755 "$cli" "$pkg/usr/bin/oxyd-cli"
fi
if (( strip )); then
    strip --strip-debug "$lib/libcef.so"
fi

cat >"$pkg/usr/bin/oxyd" <<'WRAPPER'
#!/bin/sh
# Oxyd startet mit seiner eigenen CEF-Bibliothek.
export LD_LIBRARY_PATH=/usr/lib/oxyd${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}
exec /usr/lib/oxyd/oxyd.exe "$@"
WRAPPER
chmod 755 "$pkg/usr/bin/oxyd"

cat >"$pkg/usr/share/applications/oxyd.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Oxyd
GenericName=Web Browser
GenericName[de]=Webbrowser
Comment=Im Web surfen, ohne Werbung und Telemetrie
Comment[de]=Im Web surfen, ohne Werbung und Telemetrie
Exec=oxyd %U
TryExec=oxyd
Icon=oxyd
Terminal=false
StartupWMClass=oxyd
Categories=Network;WebBrowser;
Keywords=Browser;Web;Internet;Chromium;
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
DESKTOP

install -m 644 "$icon" "$pkg/usr/share/icons/hicolor/scalable/apps/oxyd.svg"
install -m 644 "$repo/LICENSE" "$pkg/usr/share/doc/oxyd/copyright"

cat >"$pkg/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
# Chromium braucht den Sandbox-Helfer mit setuid-Bit.
chmod 4755 /usr/lib/oxyd/chrome-sandbox 2>/dev/null || true
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t -q /usr/share/icons/hicolor || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q || true
fi
exit 0
POSTINST
cat >"$pkg/DEBIAN/postrm" <<'POSTRM'
#!/bin/sh
set -e
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t -q /usr/share/icons/hicolor || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q || true
fi
exit 0
POSTRM
chmod 755 "$pkg/DEBIAN/postinst" "$pkg/DEBIAN/postrm"

installed=$(du -sk "$pkg" | cut -f1)
cat >"$pkg/DEBIAN/control" <<CONTROL
Package: oxyd
Version: $version
Section: web
Priority: optional
Architecture: amd64
Maintainer: Dominik <186676455+domi7602@users.noreply.github.com>
Installed-Size: $installed
Depends: libgtk-3-0t64 | libgtk-3-0, libnss3, libnspr4, libasound2t64 | libasound2, libgbm1, libxkbcommon0, libx11-xcb1, libxcomposite1, libxdamage1, libxrandr2, libatk-bridge2.0-0t64 | libatk-bridge2.0-0, libatspi2.0-0t64 | libatspi2.0-0, libcups2t64 | libcups2, libdrm2, libexpat1, libxfixes3, libxrender1, libxext6, libxi6, libxtst6
Recommends: tor
Description: Browser mit eingebautem Werbeblocker und Tor-Modus
 Oxyd ist ein eigener Browser auf Chromium-Basis (CEF) mit minimaler
 Oberflaeche: eingebauter Werbeblocker, private Fenster mit getrenntem
 Prozess und ein Tor-Modus ohne systemweiten Dienst.
CONTROL

mkdir -p "$out"
target=$out/oxyd_${version}_amd64.deb
dpkg-deb --root-owner-group -Zzstd -z19 --build "$pkg" "$target" >/dev/null
echo "$target"
du -h "$target" | cut -f1

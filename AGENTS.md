# Projektanweisungen

Die folgenden Befehle gelten jeweils **plattformabhängig** — auf Windows dürfen
keine Linux-Befehle (`sudo`, `install`, `cmp`, `sha256sum`, `LD_LIBRARY_PATH`,
`--ozone-platform`) ausgeführt werden.

## Linux

Nach jedem erfolgreichen Release-Build die neue Binary systemweit installieren:

```sh
sudo install -m 0755 target/release/oxyd /usr/lib/oxyd/oxyd.exe
```

Anschließend mit `cmp` oder `sha256sum` prüfen, dass die installierte Binary dem
Build entspricht.

## Windows (PowerShell)

Unter Windows ohne Linux-Features (`sandbox`, `linux-x11`) bauen:

```powershell
cargo build --release --no-default-features -p oxyd
cargo build --release -p oxyd-cli
```

Oder komplett (CEF-Prüfung/Download nach `.cef/`, Build, Bundle nach
`target\bundle\` und SHA-256-Prüfung):

```powershell
.\scripts\build-win.ps1
```

Nach dem Bauen bzw. Kopieren nach `target\bundle\` mit `Get-FileHash` prüfen,
dass die gebündelten Binaries (`oxyd.exe`, `oxyd_helper.exe`, `oxyd-cli.exe`)
dem Build unter `target\release\` entsprechen.

# Projektanweisungen

## Oxyd-Binary installieren

Nach jedem erfolgreichen Release-Build die neue Binary systemweit installieren:

```sh
sudo install -m 0755 target/release/oxyd /usr/lib/oxyd/oxyd.exe
```

Anschließend mit `cmp` oder `sha256sum` prüfen, dass die installierte Binary dem
Build entspricht.

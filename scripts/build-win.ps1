param(
    [switch]$SkipBuild,
    [switch]$SkipCefDownload,
    [switch]$SmokeTest
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot

try {
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if ((Test-Path $cargoBin) -and ($env:Path -notlike "*$cargoBin*")) {
        $env:Path = "$cargoBin;$env:Path"
    }

    # Add CMake and Ninja from Visual Studio Build Tools if not already on PATH.
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($vsPath) {
            foreach ($sub in @(
                "Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin",
                "Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja"
            )) {
                $dir = Join-Path $vsPath $sub
                if ((Test-Path $dir) -and ($env:Path -notlike "*$dir*")) {
                    $env:Path = "$dir;$env:Path"
                }
            }
        }
    }

    $cefRoot = Join-Path $RepoRoot ".cef"
    $bundleDir = Join-Path $RepoRoot "target\bundle"
    # Bundle ist ein reines Build-Artefakt: alte Dateien dürfen kein Release vergiften.
    # oxyd.ico kann von Explorer/Icon-Cache gesperrt sein; ein gleicher Hash wird unten übersprungen.
    if (Test-Path -LiteralPath $bundleDir) {
        Get-ChildItem -LiteralPath $bundleDir -Force |
            Where-Object { $_.Name -ne 'oxyd.ico' } |
            ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force }
    }
    New-Item -ItemType Directory -Force -Path $cefRoot, $bundleDir | Out-Null
    $env:CEF_PATH = $cefRoot
    Write-Host "CEF_PATH=$cefRoot"

    # Cargo ignoriert SemVer-Buildmetadaten. Beide Bindings und die Runtime
    # müssen trotzdem exakt zur Vorgabe in oxyd/Cargo.toml passen.
    $manifest = Get-Content -Raw 'oxyd\Cargo.toml'
    if ($manifest -cnotmatch '(?m)^\s*cef\s*=\s*\{\s*version\s*=\s*"=?([0-9.]+\+([0-9]+\.[0-9]+\.[0-9]+))"') {
        throw 'CEF-Version in oxyd/Cargo.toml nicht gefunden.'
    }
    $binding = $Matches[1]
    $cefVer = $Matches[2]
    $lock = Get-Content -Raw 'Cargo.lock'
    foreach ($crate in 'cef', 'cef-dll-sys') {
        $versions = [regex]::Matches($lock, "(?m)^name = `"$crate`"\r?\nversion = `"([^`"]+)`"")
        if ($versions.Count -ne 1 -or $versions[0].Groups[1].Value -cne $binding) {
            throw "CEF-Version: Cargo.lock muss $crate $binding eindeutig festlegen."
        }
    }

    function Assert-CefVersion([string]$Path) {
        $actual = (Get-Item -LiteralPath $Path).VersionInfo.ProductVersion
        if (-not $actual -or ($actual -split '\+', 2)[0] -cne $cefVer) {
            throw "CEF-Version in ${Path}: '$actual', erwartet $cefVer."
        }
        Write-Host "CEF-Version OK: $actual ($Path)"
    }

    # Dasselbe versionierte Layout wie cef-dll-sys. Keine rekursive Auswahl
    # einer beliebigen DLL aus einer alten oder parallelen Installation.
    $cefReleaseDir = Join-Path $cefRoot "$cefVer\cef_windows_x86_64"
    $lib = Join-Path $cefReleaseDir 'libcef.dll'
    $coldCache = -not (Test-Path -LiteralPath $lib -PathType Leaf)
    $pending = Join-Path $cefRoot "$cefVer.pending"
    if (Test-Path -LiteralPath $pending) {
        throw "CEF-Prüfung ausstehend für $cefVer. Falls kein Build läuft, zuerst den Cacheordner '$cefRoot\$cefVer' umbenennen, dann '$pending' entfernen und neu bauen."
    }
    if (-not $coldCache) {
        Assert-CefVersion $lib
    } elseif ($SkipCefDownload -or $SkipBuild) {
        throw "CEF-Version $cefVer fehlt: $lib. Zum Herunterladen ohne -SkipBuild und -SkipCefDownload bauen."
    } elseif (Test-Path -LiteralPath $cefReleaseDir) {
        throw "Unvollständiger CEF-Cache: $cefReleaseDir. Ordner prüfen und vor dem Neubau umbenennen."
    } else {
        [IO.File]::Open($pending, [IO.FileMode]::CreateNew).Dispose()
    }

    if (-not $SkipBuild) {
        # Bei leerem Cache lädt cef-dll-sys das geprüfte Archiv selbst.
        cargo build --locked --release -p oxyd
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo build --locked --release -p oxyd-cli
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    Assert-CefVersion $lib
    if ($coldCache) {
        # cef-dll-sys prüft die HTTP-Länge. Zusätzlich die Größe und SHA-1
        # des tatsächlich verwendeten Archivs mit dem Buildindex abgleichen.
        $index = Invoke-RestMethod -Uri 'https://cef-builds.spotifycdn.com/index.json' -TimeoutSec 60
        $entry = $index.windows64.versions | Where-Object cef_version -Like "$cefVer+*" | Select-Object -First 1
        $file = $entry.files | Where-Object type -EQ 'minimal' | Select-Object -First 1
        $metadata = Get-Content -Raw -LiteralPath (Join-Path $cefReleaseDir 'archive.json') | ConvertFrom-Json
        if (-not $file.size -or -not $file.sha1 -or $metadata.name -cne $file.name -or
            [IO.Path]::GetFileName($file.name) -cne $file.name) {
            throw "Kein passendes CEF-Archiv im Buildindex für $cefVer"
        }
        $archive = Get-Item -LiteralPath (Join-Path $cefRoot "$cefVer\$($file.name)")
        if ($archive.Length -ne [long]$file.size -or (Get-FileHash -LiteralPath $archive.FullName -Algorithm SHA1).Hash -ne $file.sha1) {
            throw 'Größe oder SHA-1 des CEF-Archivs stimmt nicht mit dem Buildindex überein.'
        }
        Remove-Item -LiteralPath $pending
    }
    Write-Host "CEF-Bundle-Quelle: $cefReleaseDir"

    Write-Host "Erstelle Bundle unter target\bundle\..."
    Remove-Item "target\bundle\oxyd_helper.exe" -Force -ErrorAction SilentlyContinue
    Copy-Item -Path "$cefReleaseDir\*" -Destination "target\bundle\" -Recurse -Force `
        -Exclude "include", "cmake", "libcef_dll", "Debug", "tests", "CMakeLists.txt", "archive.json", "*.lib", "*.pdb", "bootstrap.exe", "bootstrapc.exe"
    $resDir = Join-Path (Split-Path $cefReleaseDir -Parent) "Resources"
    if (Test-Path $resDir) {
        Copy-Item -Path "$resDir\*" -Destination "target\bundle\" -Recurse -Force
    }

    Assert-CefVersion 'target\bundle\libcef.dll'

    # Sandbox-Betrieb (CEF M138+): bootstrap.exe laeuft als oxyd.exe und laedt oxyd.dll.
    # Browser und alle Kindprozesse nutzen oxyd.exe (kein browser_subprocess_path).
    $bootstrapSrc = Join-Path $cefReleaseDir "bootstrap.exe"
    if (-not (Test-Path $bootstrapSrc)) {
        throw "bootstrap.exe nicht im CEF-Archiv gefunden ($bootstrapSrc) - fuer Windows-Sandbox erforderlich."
    }
    $pairs = @(
        @{ Src = $bootstrapSrc; Dst = "target\bundle\oxyd.exe"; Label = "oxyd.exe (CEF bootstrap)" },
        @{ Src = "target\release\oxyd.dll"; Dst = "target\bundle\oxyd.dll"; Label = "oxyd.dll" },
        @{ Src = "target\release\oxyd-cli.exe"; Dst = "target\bundle\oxyd-cli.exe"; Label = "oxyd-cli.exe" },
        # Separates Icon verhindert die Explorer-Abstuerze beim Laden aus EXE-Ressourcen.
        @{ Src = "oxyd\resources\win\cefsimple.ico"; Dst = "target\bundle\oxyd.ico"; Label = "oxyd.ico" },
        @{ Src = "LICENSE"; Dst = "target\bundle\LICENSE"; Label = "LICENSE" }
    )
    foreach ($p in $pairs) {
        $srcHash = (Get-FileHash $p.Src -Algorithm SHA256).Hash.ToLower()
        if ($p.Label -eq 'oxyd.ico' -and (Test-Path -LiteralPath $p.Dst)) {
            $existingHash = (Get-FileHash $p.Dst -Algorithm SHA256).Hash.ToLower()
            if ($existingHash -eq $srcHash) {
                Write-Host "OK: $($p.Label) bereits aktuell ($srcHash)"
                continue
            }
        }
        Copy-Item $p.Src $p.Dst -Force
        $dstHash = (Get-FileHash $p.Dst -Algorithm SHA256).Hash.ToLower()
        if ($srcHash -ne $dstHash) {
            throw "Hash-Mismatch fuer $($p.Label) ($srcHash != $dstHash)"
        }
        Write-Host "OK: $($p.Label) ($srcHash)"
    }

    if ($SmokeTest) {
        Write-Host "Starte Windows-Smoke-Test mit oxyd-cli..."
        $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
        $listener.Start()
        $smokePort = $listener.LocalEndpoint.Port
        $listener.Stop()
        $cli = "target\bundle\oxyd-cli.exe"
        # Auch CLI-Cache, Filter und Downloads vom echten Benutzerprofil trennen.
        $root = Join-Path ([IO.Path]::GetTempPath()) ("oxyd-smoke-" + [guid]::NewGuid())
        $saved = @{}
        New-Item -ItemType Directory -Path $root | Out-Null
        try {
            $overrides = @{
                USERPROFILE = Join-Path $root 'profile'
                APPDATA = Join-Path $root 'roaming'
                LOCALAPPDATA = Join-Path $root 'local'
                TEMP = Join-Path $root 'temp'
                TMP = Join-Path $root 'temp'
                TMPDIR = Join-Path $root 'temp'
                OXYD_NO_ADBLOCK = '1'  # Keine Filterdownloads; tests/security.py prüft den Blocker.
                OXYD_TOR_NO_DOWNLOAD = '1'
            }
            foreach ($name in $overrides.Keys) {
                $saved[$name] = [Environment]::GetEnvironmentVariable($name)
                [Environment]::SetEnvironmentVariable($name, $overrides[$name])
            }
            foreach ($dir in $env:USERPROFILE, $env:APPDATA, $env:LOCALAPPDATA, $env:TEMP) {
                [IO.Directory]::CreateDirectory($dir) | Out-Null
            }

            # Ein benanntes Testprofil verhindert die Übernahme eines belegten Ports.
            & $cli --port $smokePort up --profile smoke --url about:blank --bundle "$PWD\target\bundle"
            if ($LASTEXITCODE -ne 0) { throw "Smoke-Test: Start fehlgeschlagen ($LASTEXITCODE)" }
            try {
                & $cli --port $smokePort status
                if ($LASTEXITCODE -ne 0) { throw "Smoke-Test: Status fehlgeschlagen ($LASTEXITCODE)" }
                $state = & $cli --port $smokePort eval "document.readyState"
                if ($LASTEXITCODE -ne 0 -or $state -ne 'complete') {
                    throw "Smoke-Test: unerwarteter readyState=$state ($LASTEXITCODE)"
                }
                if (-not (Test-Path -LiteralPath "$root\local\Oxyd\cache") -or
                    (Test-Path -LiteralPath "$root\local\Oxyd\filters")) {
                    throw "Smoke-Test: isolierter Cache fehlt oder Filterverzeichnis wurde angelegt"
                }
                Write-Host "readyState=$state"
            } finally {
                & $cli --port $smokePort down
                if ($LASTEXITCODE -ne 0) { throw "Smoke-Test: Stop fehlgeschlagen ($LASTEXITCODE)" }
            }
        } finally {
            foreach ($name in $saved.Keys) {
                if ($null -eq $saved[$name]) {
                    Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
                } else {
                    [Environment]::SetEnvironmentVariable($name, $saved[$name])
                }
            }
            Remove-Item -LiteralPath $root -Recurse -Force
        }
    }
} finally {
    Pop-Location
}

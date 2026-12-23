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
    New-Item -ItemType Directory -Force -Path $cefRoot, "target\bundle" | Out-Null
    $env:CEF_PATH = $cefRoot
    Write-Host "CEF_PATH=$cefRoot"

    if (-not $SkipBuild) {
        Write-Host "Baue oxyd..."
        cargo build --release -p oxyd
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

        Write-Host "Baue oxyd-cli..."
        cargo build --release -p oxyd-cli
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    $lib = Get-ChildItem -Path $cefRoot -Recurse -Filter "libcef.dll" -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $lib) {
        if ($SkipCefDownload) {
            throw "libcef.dll nicht unter .cef gefunden (und -SkipCefDownload gesetzt)."
        }
        $toml = Get-Content "oxyd\Cargo.toml" -Raw
        if ($toml -match 'cef\s*=\s*\{\s*version\s*=\s*"[^"]+\+([0-9]+\.[0-9]+\.[0-9]+)"') {
            $cefVer = $Matches[1]
        } else {
            throw "CEF-Version in oxyd/Cargo.toml nicht gefunden."
        }
        Write-Host "Lade CEF $cefVer (exakt) fuer windows64 vom Spotify-CDN..."
        $index = Invoke-RestMethod -Uri "https://cef-builds.spotifycdn.com/index.json"
        $entry = $index.windows64.versions | Where-Object { $_.cef_version -like "$cefVer+*" } | Select-Object -First 1
        if (-not $entry) { throw "Kein exakter windows64-Build fuer CEF $cefVer gefunden." }
        $file = $entry.files | Where-Object { $_.type -eq "minimal" } | Select-Object -First 1
        if (-not $file) { throw "Kein minimal-Archiv fuer $($entry.cef_version) gefunden." }
        $url = "https://cef-builds.spotifycdn.com/$($file.name)"
        $archive = Join-Path $cefRoot $file.name
        Write-Host "Download: $url"
        curl.exe -fsSL -o $archive $url
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $actualSize = (Get-Item $archive).Length
        $actualSha1 = (Get-FileHash $archive -Algorithm SHA1).Hash.ToLowerInvariant()
        if ($file.sha1 -and ($actualSha1 -ne $file.sha1.ToLowerInvariant() -or ($file.size -and $actualSize -ne [long]$file.size))) {
            Remove-Item $archive -Force -ErrorAction SilentlyContinue
            throw "SHA-1-/Groessenpruefung des CEF-Archivs fehlgeschlagen."
        }
        tar.exe -xf $archive -C $cefRoot
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        Remove-Item $archive -Force
        $lib = Get-ChildItem -Path $cefRoot -Recurse -Filter "libcef.dll" | Select-Object -First 1
        if (-not $lib) { throw "libcef.dll nach dem Entpacken nicht gefunden." }
    }

    $cefReleaseDir = $lib.DirectoryName
    Write-Host "CEF-Bundle-Quelle: $cefReleaseDir"

    Write-Host "Erstelle Bundle unter target\bundle\..."
    Remove-Item "target\bundle\oxyd_helper.exe" -Force -ErrorAction SilentlyContinue
    Copy-Item -Path "$cefReleaseDir\*" -Destination "target\bundle\" -Recurse -Force `
        -Exclude "include", "cmake", "libcef_dll", "Debug", "tests", "CMakeLists.txt", "archive.json", "*.lib", "*.pdb", "bootstrap.exe", "bootstrapc.exe"
    $resDir = Join-Path (Split-Path $cefReleaseDir -Parent) "Resources"
    if (Test-Path $resDir) {
        Copy-Item -Path "$resDir\*" -Destination "target\bundle\" -Recurse -Force
    }

    # Sandbox-Betrieb (CEF M138+): bootstrap.exe laeuft als oxyd.exe und laedt oxyd.dll.
    # Browser und alle Kindprozesse nutzen oxyd.exe (kein browser_subprocess_path).
    $bootstrapSrc = Join-Path $cefReleaseDir "bootstrap.exe"
    if (-not (Test-Path $bootstrapSrc)) {
        throw "bootstrap.exe nicht im CEF-Archiv gefunden ($bootstrapSrc) - fuer Windows-Sandbox erforderlich."
    }
    $pairs = @(
        @{ Src = $bootstrapSrc; Dst = "target\bundle\oxyd.exe"; Label = "oxyd.exe (CEF bootstrap)" },
        @{ Src = "target\release\oxyd.dll"; Dst = "target\bundle\oxyd.dll"; Label = "oxyd.dll" },
        @{ Src = "target\release\oxyd-cli.exe"; Dst = "target\bundle\oxyd-cli.exe"; Label = "oxyd-cli.exe" }
    )
    foreach ($p in $pairs) {
        Copy-Item $p.Src $p.Dst -Force
        $srcHash = (Get-FileHash $p.Src -Algorithm SHA256).Hash.ToLower()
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
        & $cli --port $smokePort up --url about:blank --bundle "$PWD\target\bundle"
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        try {
            & $cli --port $smokePort status
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            $state = & $cli --port $smokePort eval "document.readyState"
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            Write-Host "readyState=$state"
        } finally {
            & $cli --port $smokePort down
        }
    }
} finally {
    Pop-Location
}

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
        Write-Host "Baue oxyd (Windows, --no-default-features)..."
        cargo build --release --no-default-features -p oxyd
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
        Write-Host "Lade CEF $cefVer fuer windows64 vom Spotify-CDN..."
        $index = Invoke-RestMethod -Uri "https://cef-builds.spotifycdn.com/index.json"
        $entry = $index.windows64.versions | Where-Object { $_.cef_version -like "$cefVer+*" } | Select-Object -First 1
        if (-not $entry) {
            $major = ($cefVer -split '\.')[0]
            $entry = $index.windows64.versions | Where-Object { $_.cef_version -like "$major.*" -and $_.channel -eq "stable" } | Select-Object -First 1
        }
        if (-not $entry) { throw "Kein windows64-Build fuer CEF $cefVer gefunden." }
        $file = $entry.files | Where-Object { $_.type -eq "minimal" } | Select-Object -First 1
        if (-not $file) { throw "Kein minimal-Archiv fuer $($entry.cef_version) gefunden." }
        $url = "https://cef-builds.spotifycdn.com/$($file.name)"
        $archive = Join-Path $cefRoot $file.name
        Write-Host "Download: $url"
        curl.exe -fsSL -o $archive $url
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        tar.exe -xf $archive -C $cefRoot
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        Remove-Item $archive -Force
        $lib = Get-ChildItem -Path $cefRoot -Recurse -Filter "libcef.dll" | Select-Object -First 1
        if (-not $lib) { throw "libcef.dll nach dem Entpacken nicht gefunden." }
    }

    $cefReleaseDir = $lib.DirectoryName
    Write-Host "CEF-Bundle-Quelle: $cefReleaseDir"

    Write-Host "Erstelle Bundle unter target\bundle\..."
    Copy-Item -Path "$cefReleaseDir\*" -Destination "target\bundle\" -Recurse -Force `
        -Exclude "include", "cmake", "libcef_dll", "Debug", "tests", "CMakeLists.txt", "archive.json", "*.lib", "*.pdb"
    $resDir = Join-Path (Split-Path $cefReleaseDir -Parent) "Resources"
    if (Test-Path $resDir) {
        Copy-Item -Path "$resDir\*" -Destination "target\bundle\" -Recurse -Force
    }

    foreach ($bin in @("oxyd.exe", "oxyd_helper.exe", "oxyd-cli.exe")) {
        $src = Join-Path "target\release" $bin
        $dst = Join-Path "target\bundle" $bin
        Copy-Item $src $dst -Force
        $srcHash = (Get-FileHash $src -Algorithm SHA256).Hash.ToLower()
        $dstHash = (Get-FileHash $dst -Algorithm SHA256).Hash.ToLower()
        if ($srcHash -ne $dstHash) {
            throw "Hash-Mismatch fuer $bin ($srcHash != $dstHash)"
        }
        Write-Host "OK: $bin ($srcHash)"
    }

    if ($SmokeTest) {
        Write-Host "Starte Windows-Smoke-Test mit oxyd-cli..."
        & "target\bundle\oxyd-cli.exe" up --url about:blank --bundle "$PWD\target\bundle"
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        try {
            & "target\bundle\oxyd-cli.exe" status
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            $title = & "target\bundle\oxyd-cli.exe" eval "document.readyState"
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            Write-Host "readyState=$title"
        } finally {
            & "target\bundle\oxyd-cli.exe" down
        }
    }
} finally {
    Pop-Location
}

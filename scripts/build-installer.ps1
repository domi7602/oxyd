param(
    [Parameter(Mandatory = $true)][string]$StageDir,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [Parameter(Mandatory = $true)][string]$AppVersion,
    [switch]$Test
)

$ErrorActionPreference = 'Stop'
$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot
try {
    if ($AppVersion -cnotmatch '\A[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\z' -or $AppVersion.Contains('--')) {
        throw "Ungültige Installer-Version: $AppVersion"
    }
    $StageDir = (Resolve-Path -LiteralPath $StageDir).Path
    $OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    foreach ($required in 'oxyd.exe', 'oxyd.dll', 'oxyd-cli.exe', 'libcef.dll', 'icudtl.dat', 'resources.pak', 'oxyd.ico', 'LICENSE') {
        if (-not (Test-Path -LiteralPath (Join-Path $StageDir $required) -PathType Leaf)) {
            throw "Installer-Stage unvollständig: $required"
        }
    }
    if (-not (Test-Path -LiteralPath (Join-Path $StageDir 'locales') -PathType Container)) {
        throw 'Installer-Stage unvollständig: locales'
    }

    $iscc = Get-Command 'ISCC.exe' -ErrorAction SilentlyContinue
    if ($iscc) {
        $isccPath = $iscc.Source
    } else {
        $fallback = 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe'
        if (-not (Test-Path -LiteralPath $fallback)) {
            throw 'Inno Setup 6 fehlt. In CI wird es vorher installiert.'
        }
        $isccPath = $fallback
    }

    function Invoke-SetupBuild([string]$Version, [string]$Destination, [string[]]$ExtraDefines) {
        New-Item -ItemType Directory -Force -Path $Destination | Out-Null
        $arguments = @(
            "/DAppVersion=$Version",
            "/DStageDir=$StageDir",
            "/DOutDir=$Destination"
        ) + $ExtraDefines + @('scripts\oxyd.iss')
        & $isccPath @arguments | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "Inno Setup fehlgeschlagen: $LASTEXITCODE" }
        $path = Join-Path $Destination "oxyd_${Version}_win64_setup.exe"
        if (-not (Test-Path -LiteralPath $path -PathType Leaf) -or (Get-Item -LiteralPath $path).Length -eq 0) {
            throw "Installer wurde nicht erzeugt: $path"
        }
        return $path
    }

    $setup = Invoke-SetupBuild $AppVersion $OutDir @()
    if ($Test) {
        $testRoot = Join-Path ([IO.Path]::GetTempPath()) ('oxyd-installer-build-' + [guid]::NewGuid())
        try {
            # Eigene AppId und eigener Name: keine Überschneidung mit einer echten Oxyd-Installation.
            $testAppId = '{{2F4D6A8C-9B1E-4C7A-8D2F-6A3C5B7D9E10}'
            $defines = @('/DAppName=Oxyd Installer Test', '/DAppGroup=Oxyd Installer Test', "/DAppId=$testAppId")
            $legacy = Invoke-SetupBuild '0.0.0-legacy' (Join-Path $testRoot 'legacy') $defines
            $current = Invoke-SetupBuild $AppVersion (Join-Path $testRoot 'current') $defines
            $work = Join-Path ([IO.Path]::GetTempPath()) ('oxyd-installer-' + [guid]::NewGuid())
            & (Join-Path $PSScriptRoot 'test-installer.ps1') -Installer $current -LegacyInstaller $legacy -ExpectedVersion $AppVersion -WorkRoot $work
            if ($LASTEXITCODE -ne 0) { throw "Installer-Test fehlgeschlagen: $LASTEXITCODE" }
        } finally {
            Remove-Item -LiteralPath $testRoot -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    Write-Output $setup
} finally {
    Pop-Location
}

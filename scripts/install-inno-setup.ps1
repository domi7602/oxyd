$ErrorActionPreference = 'Stop'
$version = '6.7.4'
$sha256 = 'A549929319F9120716677C685535CA4671E4B937B5FDC87E2585F32D8EB30E8C'
$url = "https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-$version.exe"
$fallback = 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe'

if (Test-Path -LiteralPath $fallback) {
    $existing = (Get-Item -LiteralPath $fallback).VersionInfo.ProductVersion
    if ($existing -like "$version*") {
        Write-Output "Inno Setup $existing bereits vorhanden"
        exit 0
    }
}

$installer = Join-Path ([IO.Path]::GetTempPath()) "innosetup-$version.exe"
Invoke-WebRequest -Uri $url -OutFile $installer
$actual = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash
if ($actual -cne $sha256) {
    Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue
    throw "Inno Setup SHA-256 stimmt nicht: $actual"
}
$process = Start-Process -FilePath $installer -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-' -Wait -PassThru
if ($process.ExitCode -ne 0) { throw "Inno Setup Installation fehlgeschlagen: $($process.ExitCode)" }
if (-not (Test-Path -LiteralPath $fallback)) { throw "Inno Setup Compiler fehlt nach Installation: $fallback" }
Write-Output "Inno Setup $version installiert und SHA-256-geprüft"

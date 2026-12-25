param(
    [Parameter(Mandatory = $true)][string]$Installer,
    [Parameter(Mandatory = $true)][string]$LegacyInstaller,
    [Parameter(Mandatory = $true)][string]$ExpectedVersion,
    [Parameter(Mandatory = $true)][string]$WorkRoot
)

$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path -LiteralPath $Installer).Path
$LegacyInstaller = (Resolve-Path -LiteralPath $LegacyInstaller).Path
$WorkRoot = [IO.Path]::GetFullPath($WorkRoot)
$tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
$leaf = Split-Path -Leaf $WorkRoot
if (-not $WorkRoot.StartsWith($tempRoot + '\', [StringComparison]::OrdinalIgnoreCase) -or
    $leaf -notlike 'oxyd-installer-*') {
    throw "Installer-Test braucht einen neuen oxyd-installer-GUID-Ordner unter TEMP: $WorkRoot"
}
if (Test-Path -LiteralPath $WorkRoot) {
    throw "Installer-Test-Arbeitsordner existiert bereits: $WorkRoot"
}
$existing = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
    Where-Object DisplayName -like 'Oxyd*'
if ($existing) {
    throw 'Installer-Test verweigert: Auf diesem System ist bereits Oxyd installiert.'
}
$defaultInstall = Join-Path $env:LOCALAPPDATA 'Programs\Oxyd'
if (Test-Path -LiteralPath $defaultInstall) {
    throw 'Installer-Test verweigert: Der Standard-Installationsordner existiert bereits.'
}

$names = 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'TEMP', 'TMP', 'TMPDIR'
$saved = @{}
foreach ($name in $names) { $saved[$name] = [Environment]::GetEnvironmentVariable($name) }
$success = $false
$processes = @()
try {
    $app = Join-Path $WorkRoot 'app'
    $profile = Join-Path $WorkRoot 'profile'
    $roaming = Join-Path $WorkRoot 'roaming'
    $local = Join-Path $WorkRoot 'local'
    $temp = Join-Path $WorkRoot 'temp'
    foreach ($dir in $app, $profile, $roaming, $local, $temp) {
        [IO.Directory]::CreateDirectory($dir) | Out-Null
    }
    $env:USERPROFILE = $profile
    $env:APPDATA = $roaming
    $env:LOCALAPPDATA = $local
    $env:TEMP = $temp
    $env:TMP = $temp
    $env:TMPDIR = $temp

    $marker = Join-Path $roaming 'Oxyd\installer-test.marker'
    $localMarker = Join-Path $local 'Oxyd\installer-test.marker'
    foreach ($path in $marker, $localMarker) {
        [IO.Directory]::CreateDirectory((Split-Path -Parent $path)) | Out-Null
        [IO.File]::WriteAllText($path, 'profil muss bleiben', [Text.UTF8Encoding]::new($false))
    }
    foreach ($obsolete in 'bootstrap.exe', 'bootstrapc.exe', 'oxyd_helper.exe') {
        [IO.File]::WriteAllText((Join-Path $app $obsolete), 'alt', [Text.UTF8Encoding]::new($false))
    }

    # Laufende alte und neue Prozessnamen müssen vom Installer geschlossen werden.
    # Notepad hat ein Fenster und wird von Restart Manager zuverlässig erfasst.
    $editor = Join-Path $env:SystemRoot 'System32\notepad.exe'
    $document = Join-Path $WorkRoot 'test.txt'
    [IO.File]::WriteAllText($document, 'installer process test', [Text.UTF8Encoding]::new($false))
    $runningExe = Join-Path $WorkRoot 'oxyd.exe'
    $runningCli = Join-Path $WorkRoot 'oxyd-cli.exe'
    Copy-Item -LiteralPath $editor -Destination $runningExe
    Copy-Item -LiteralPath $editor -Destination $runningCli
    $processes += Start-Process -FilePath $runningExe -ArgumentList $document -PassThru -WindowStyle Hidden
    $processes += Start-Process -FilePath $runningCli -ArgumentList $document -PassThru -WindowStyle Hidden

    function Start-Silent([string]$File, [string[]]$Arguments) {
        $info = [Diagnostics.ProcessStartInfo]::new()
        $info.FileName = $File
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        foreach ($argument in $Arguments) { [void]$info.ArgumentList.Add($argument) }
        $process = [Diagnostics.Process]::Start($info)
        if (-not $process.WaitForExit(300000)) {
            $process.Kill($true)
            throw "Prozess $File hat das 5-Minuten-Timeout überschritten"
        }
        if ($process.ExitCode -ne 0) {
            throw "Prozess $File endete mit $($process.ExitCode)"
        }
    }

    function Wait-Removed([string]$Path, [string]$Label) {
        # Inno beendet zuerst den Original-Uninstaller; der TEMP-Klon löscht
        # unins000.exe erst danach. Direkt nach WaitForExit ist das ein Race.
        $deadline = [DateTime]::UtcNow.AddSeconds(15)
        while ((Test-Path -LiteralPath $Path) -and [DateTime]::UtcNow -lt $deadline) {
            Start-Sleep -Milliseconds 100
        }
        if (Test-Path -LiteralPath $Path) { throw "Deinstallation hat $Label nicht entfernt" }
    }

    function Install-Silent([string]$File, [string]$Label) {
        Start-Silent $File @(
            '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-',
            '/TASKS=!startmenuicons,!desktopicon',
            "/DIR=$app", "/LOG=$WorkRoot\install-$Label.log"
        )
    }

    function Assert-UninstallEntry([string]$Version) {
        $entry = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
            Where-Object { $_.InstallLocation -and [IO.Path]::GetFullPath($_.InstallLocation).TrimEnd('\') -eq $app.TrimEnd('\') } |
            Select-Object -First 1
        if (-not $entry) { throw 'Kein Deinstallationseintrag für Testinstallation' }
        $expectedKey = '{2F4D6A8C-9B1E-4C7A-8D2F-6A3C5B7D9E10}_is1'
        if ($entry.PSChildName -cne $expectedKey) { throw "Falscher Deinstallations-Registry-Key: $($entry.PSChildName) statt $expectedKey" }
        if (-not $entry.DisplayName.StartsWith('Oxyd Installer Test')) { throw "Falscher Test-AppName: $($entry.DisplayName)" }
        if ($entry.DisplayVersion -ne $Version) { throw "Falsche Testversion: $($entry.DisplayVersion) statt $Version" }
        if ($entry.DisplayIcon -notlike '*oxyd.ico*') { throw "Deinstallationsicon ist nicht oxyd.ico: $($entry.DisplayIcon)" }
        $machineEntry = Get-ItemProperty 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
            'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
            Where-Object { $_.InstallLocation -and [IO.Path]::GetFullPath($_.InstallLocation).TrimEnd('\') -eq $app.TrimEnd('\') }
        if ($machineEntry) { throw 'Installation hat unerwartet einen HKLM-Deinstallationseintrag erzeugt' }
    }

    Install-Silent $LegacyInstaller 'legacy'
    foreach ($required in 'oxyd.exe', 'oxyd.dll', 'oxyd.ico', 'unins000.exe') {
        if (-not (Test-Path -LiteralPath (Join-Path $app $required) -PathType Leaf)) {
            throw "Legacy-Installation unvollständig: $required"
        }
    }
    foreach ($obsolete in 'bootstrap.exe', 'bootstrapc.exe', 'oxyd_helper.exe') {
        if (Test-Path -LiteralPath (Join-Path $app $obsolete)) {
            throw "Altdatei nach Legacy-Installation noch vorhanden: $obsolete"
        }
    }
    foreach ($process in $processes) {
        if (-not $process.HasExited) { throw "Laufender Prozess wurde vom Installer nicht geschlossen: $($process.ProcessName)" }
    }
    Assert-UninstallEntry '0.0.0-legacy'

    # Alte Payload überschreiben und danach echten Versions-Upgrade prüfen.
    [IO.File]::WriteAllText((Join-Path $app 'oxyd.dll'), 'alt', [Text.UTF8Encoding]::new($false))
    Install-Silent $Installer 'current'
    $dll = [IO.File]::ReadAllBytes((Join-Path $app 'oxyd.dll'))
    if ($dll.Length -lt 1024 -or $dll[0] -ne 0x4D -or $dll[1] -ne 0x5A) {
        throw 'Upgrade hat oxyd.dll nicht durch die aktuelle Payload ersetzt'
    }
    Assert-UninstallEntry $ExpectedVersion
    if (-not (Test-Path -LiteralPath $marker) -or -not (Test-Path -LiteralPath $localMarker)) {
        throw 'Profilmarker nach Upgrade verloren'
    }

    Start-Silent (Join-Path $app 'unins000.exe') @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-')
    foreach ($removed in 'oxyd.exe', 'oxyd.dll', 'unins000.exe') {
        Wait-Removed (Join-Path $app $removed) $removed
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    do {
        $remaining = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
            Where-Object { $_.InstallLocation -and [IO.Path]::GetFullPath($_.InstallLocation).TrimEnd('\') -eq $app.TrimEnd('\') }
        if (-not $remaining) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    if ($remaining) { throw 'Deinstallationseintrag blieb erhalten' }
    if (-not (Test-Path -LiteralPath $marker) -or -not (Test-Path -LiteralPath $localMarker)) {
        throw 'Profilmarker nach Deinstallation verloren'
    }
    $success = $true
    Write-Output 'OK: isolierter Legacy-Upgrade, Prozess-Schluss, externe Icons und profilerhaltende Deinstallation'
} finally {
    foreach ($process in $processes) {
        if ($null -ne $process) {
            try {
                if (-not $process.HasExited) {
                    $process.Kill($true)
                    [void]$process.WaitForExit(5000)
                }
            } catch {
                # Bereits beendet.
            } finally {
                $process.Dispose()
            }
        }
    }
    foreach ($name in $names) {
        [Environment]::SetEnvironmentVariable($name, $saved[$name])
    }
    if ($success) {
        Remove-Item -LiteralPath $WorkRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

param()
. "$PSScriptRoot/release-common.ps1"

$root = Resolve-PaneRoot $PSScriptRoot
$app = Join-Path $root 'app'
$exe = Join-Path $app 'spark233.exe'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\spark233'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$programs = [Environment]::GetFolderPath('Programs')
$shortcutPath = Join-Path $programs 'spark233/spark233.lnk'
$registration = Get-ItemProperty -LiteralPath $uninstallKey -Name InstallLocation
if ($registration.InstallLocation -ne $root) { throw "This directory is not the registered installation: $root" }
Assert-PanePath $app $root
Assert-PanePath $shortcutPath $programs
if (Get-Process spark233 -ErrorAction SilentlyContinue | Where-Object Path -eq $exe) {
    throw 'Quit the installed spark233 from its tray menu before uninstalling.'
}

$dataDir = if ($env:PANE_RUST_DATA_DIR) { $env:PANE_RUST_DATA_DIR } else { Join-Path $env:LOCALAPPDATA 'PaneRust' }
if (Test-Path -LiteralPath (Join-Path $dataDir 'win-v.json')) {
    $restore = Start-Process -FilePath $exe -ArgumentList '--restore-winv' -WindowStyle Hidden -PassThru -Wait
    if ($restore.ExitCode -ne 0) { throw "Win+V restoration failed (exit $($restore.ExitCode))." }
    Write-Host 'Win+V registry settings restored. Sign out and back in to reload the system shortcut.'
}
Remove-PaneTree $app $root

$startup = Get-ItemProperty -LiteralPath $runKey -Name 'PaneRust' -ErrorAction SilentlyContinue
if (Test-PaneStartupCommand $startup.PaneRust $exe) {
    Remove-ItemProperty -LiteralPath $runKey -Name 'PaneRust'
}
if (Test-Path -LiteralPath $shortcutPath) {
    $shell = New-Object -ComObject WScript.Shell
    if ($shell.CreateShortcut($shortcutPath).TargetPath -eq $exe) {
        Remove-Item -LiteralPath $shortcutPath
        $shortcutDir = Split-Path $shortcutPath -Parent
        if (!(Get-ChildItem -LiteralPath $shortcutDir -Force)) { Remove-Item -LiteralPath $shortcutDir }
    }
}
Remove-Item -LiteralPath $uninstallKey
Remove-Item -LiteralPath "$root/release-common.ps1","$root/uninstall-spark233.ps1"
if (!(Get-ChildItem -LiteralPath $root -Force)) { Remove-Item -LiteralPath $root }
Write-Host 'Uninstalled spark233. User data was kept.'

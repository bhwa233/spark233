param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs/spark233'),
    [switch]$Autostart,
    [string]$DisplayVersion
)
. "$PSScriptRoot/release-common.ps1"

$root = Resolve-PaneRoot $InstallDir
$app = Join-Path $root 'app'
$exe = Join-Path $app 'spark233.exe'
$payload = Join-Path $PSScriptRoot 'payload'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\spark233'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$programs = [Environment]::GetFolderPath('Programs')
$shortcutPath = Join-Path $programs 'spark233/spark233.lnk'
Assert-PanePath $shortcutPath $programs
$shell = New-Object -ComObject WScript.Shell
$existing = Get-ItemProperty -LiteralPath $uninstallKey -Name InstallLocation -ErrorAction SilentlyContinue
if ($existing -and $existing.InstallLocation -ne $root) {
    throw "spark233 is already installed at $($existing.InstallLocation)"
}
if (!$existing -and (Test-Path -LiteralPath $app)) {
    throw "The application directory already exists and is not registered: $app"
}
if ((Test-Path -LiteralPath $shortcutPath) -and $shell.CreateShortcut($shortcutPath).TargetPath -ne $exe) {
    throw "The existing shortcut points outside this installation: $shortcutPath"
}
if ($Autostart) {
    $startup = Get-ItemProperty -LiteralPath $runKey -Name 'PaneRust' -ErrorAction SilentlyContinue
    if ($startup -and !(Test-PaneStartupCommand $startup.PaneRust $exe)) {
        throw 'The existing spark233 startup entry points outside this installation.'
    }
}
if (Get-Process spark233 -ErrorAction SilentlyContinue | Where-Object Path -eq $exe) {
    throw 'Quit the installed spark233 from its tray menu before installing.'
}
Get-Item -LiteralPath (Join-Path $payload 'spark233.exe') | Out-Null
$stage = Join-Path $root 'app.new'
$previous = Join-Path $root 'app.old'
foreach ($path in @($app, $stage, $previous)) { Assert-PanePath $path $root }
if (Test-Path -LiteralPath $previous) {
    throw "A previous install was interrupted. Inspect $app and $previous before retrying."
}
# Stage beside app so replacement uses directory renames on the same volume.
New-Item -ItemType Directory -Path $stage | Out-Null
$savedApp = $false
$activated = $false
try {
    if (Test-Path -LiteralPath $app) {
        # Retain files outside the release inventory, including data stored beside the executable.
        if (Get-ChildItem -LiteralPath $app -Recurse -Force | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint }) {
            throw "The application directory contains a link: $app"
        }
        Get-ChildItem -LiteralPath $app -Force | Copy-Item -Destination $stage -Recurse
    }
    Get-ChildItem -LiteralPath $payload -Force | Copy-Item -Destination $stage -Recurse -Force
    if (Test-Path -LiteralPath $app) {
        Move-PaneTree $app $previous $root
        $savedApp = $true
    }
    Move-PaneTree $stage $app $root
    $activated = $true
    Copy-Item -LiteralPath "$PSScriptRoot/uninstall-spark233.ps1","$PSScriptRoot/release-common.ps1" -Destination $root -Force
} catch {
    if ($activated) { Move-PaneTree $app $stage $root }
    if ($savedApp) { Move-PaneTree $previous $app $root }
    Remove-PaneTree $stage $root
    throw
}

New-Item -ItemType Directory -Force -Path (Split-Path $shortcutPath -Parent) | Out-Null
$shortcut = $shell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = $exe
$shortcut.WorkingDirectory = $app
$shortcut.Save()
if ($Autostart) {
    Set-ItemProperty -LiteralPath $runKey -Name 'PaneRust' -Value ('"{0}" --autostart' -f $exe)
}

$engine = Join-Path $env:SystemRoot 'System32/WindowsPowerShell/v1.0/powershell.exe'
$command = '"{0}" -NoProfile -ExecutionPolicy Bypass -File "{1}"' -f $engine,(Join-Path $root 'uninstall-spark233.ps1')
New-Item -Path $uninstallKey -Force | Out-Null
$registration = @{
    DisplayName = 'spark233'
    Publisher = 'spark233'
    DisplayIcon = $exe
    InstallLocation = $root
    UninstallString = $command
    NoModify = 1
    NoRepair = 1
}
if ($DisplayVersion) { $registration.DisplayVersion = $DisplayVersion }
foreach ($entry in $registration.GetEnumerator()) {
    Set-ItemProperty -LiteralPath $uninstallKey -Name $entry.Key -Value $entry.Value
}
if ($savedApp) { Remove-PaneTree $previous $root }
Write-Host "Installed spark233 to $root"

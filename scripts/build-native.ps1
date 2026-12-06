#requires -Version 7.0
param([string]$StageDirectory = (Join-Path $PSScriptRoot '../out/native-payload'))
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../src/Pane.Native'
$stage = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($StageDirectory)
$build = Join-Path $PSScriptRoot '../out/pane-native'
New-Item -ItemType Directory -Force -Path $stage, $build | Out-Null
$sources = Get-ChildItem -LiteralPath $source -File -Filter '*.cpp' | Sort-Object Name
$libs = 'user32', 'gdi32', 'windowscodecs', 'powrprof', 'propsys', 'advapi32', 'urlmon', 'shell32',
    'shlwapi', 'ole32', 'oleaut32', 'uiautomationcore', 'uuid', 'dwrite', 'iphlpapi'
$flags = '/nologo', '/utf-8', '/std:c++17', '/EHsc', '/MT', '/W4', '/WX', '/LD'
$link = '/link', '/PDBALTPATH:%_PDB%', "/OUT:$build/Pane.Native.dll", "/IMPLIB:$build/Pane.Native.lib"
& cl.exe @flags @($sources.FullName) "/Fo$build/" @link @($libs | ForEach-Object { "$_.lib" })
if ($LASTEXITCODE -ne 0) { throw 'Pane.Native build failed. Use x64 Visual Studio Developer PowerShell.' }
Copy-Item -LiteralPath (Join-Path $build 'Pane.Native.dll') -Destination $stage -Force

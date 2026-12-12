param(
    [string]$OutDir = "dist/spark233-setup",
    [Parameter(Mandatory)][string]$NativePayloadRoot,
    [switch]$NoBuild,
    [switch]$Release
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$versionFile = Join-Path $root 'src/Pane.Rust/release-version.txt'
if ($Release) {
    # The release binary must embed the selected version; a staged binary cannot be relabeled safely.
    if ($NoBuild) { throw 'Release packaging must rebuild spark233 with the new version.' }
    $date = [DateTimeOffset]::UtcNow.ToOffset([TimeSpan]::FromHours(8)).ToString('yyyy.M.d', [cultureinfo]::InvariantCulture)
    $prefix = "spark233-v$date"
    $tags = git -C $root tag --list $prefix "$prefix.*"
    if ($LASTEXITCODE) { throw 'Cannot read release tags.' }
    $revision = 0
    foreach ($tag in $tags) {
        if ($tag -eq $prefix) { $revision = [Math]::Max($revision, 1) }
        elseif ($tag.Substring($prefix.Length) -match '^\.(\d+)$') {
            $revision = [Math]::Max($revision, [int]$Matches[1])
        }
    }
    $version = if ($revision) { "$date.$($revision + 1)" } else { $date }
    Set-Content -LiteralPath $versionFile -Value $version -Encoding Ascii
    Write-Host "Release tag: spark233-v$version"
} else {
    $version = (Get-Content -LiteralPath $versionFile -Raw).Trim()
}
$out = Join-Path $root $OutDir
$payload = Join-Path $out "payload"
if (Test-Path $payload) {
    $resolvedPayload = (Resolve-Path -LiteralPath $payload).Path
    $expectedPayload = Join-Path ((Resolve-Path -LiteralPath $out).Path) 'payload'
    if ($resolvedPayload -ne $expectedPayload -or (Get-Item -LiteralPath $resolvedPayload).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Cannot replace unexpected setup payload: $resolvedPayload"
    }
    Remove-Item -LiteralPath $resolvedPayload -Recurse -Force
}
& (Join-Path $PSScriptRoot "package-rust-portable.ps1") -OutDir (Join-Path $OutDir "payload") -NativePayloadRoot $NativePayloadRoot -NoBuild:$NoBuild

$zipPath = Join-Path $out "spark233-payload.zip"
if (Test-Path $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
Compress-Archive -Path (Join-Path $payload "*") -DestinationPath $zipPath -Force

foreach ($script in @("install-spark233.ps1", "uninstall-spark233.ps1", "release-common.ps1")) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $script) -Destination $out -Force
}

$work = Join-Path $root ('src/Pane.Setup/bin/spark233-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$setupPayload = Join-Path $work 'setup.zip'
Compress-Archive -LiteralPath @($payload, "$out/install-spark233.ps1", "$out/uninstall-spark233.ps1", "$out/release-common.ps1") -DestinationPath $setupPayload
$setupProject = Join-Path $root 'src/Pane.Setup/Pane.Setup.csproj'
& dotnet.exe publish $setupProject -c Release -r win-x64 "-p:Version=$version" "-p:PayloadPath=$setupPayload" -o $work
if ($LASTEXITCODE) { throw 'spark233 setup executable build failed.' }
$versionedInstaller = Join-Path $out "spark233-setup-$version.exe"
Copy-Item -LiteralPath (Join-Path $work 'spark233-setup.exe') -Destination $versionedInstaller -Force

$sums = Get-ChildItem $out -File | Where-Object { $_.Name -ne "SHA256SUMS.txt" } | Sort-Object Name | ForEach-Object {
    $hash = (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $($_.Name)"
}
Set-Content -Path (Join-Path $out "SHA256SUMS.txt") -Value $sums -Encoding Ascii

Write-Host "Packaged spark233 setup bundle to $out"

param(
    [string]$OutDir = "dist/spark233-portable",
    [Parameter(Mandatory)][string]$NativePayloadRoot,
    [switch]$NoBuild
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$out = Join-Path $root $OutDir
$crate = Join-Path $root "src/Pane.Rust"
Push-Location $root
try {
    $metadata = & cargo metadata --no-deps --format-version 1 --locked --manifest-path (Join-Path $crate 'Cargo.toml') | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Cannot locate Cargo build output.' }
    $target = $metadata.target_directory
} finally {
    Pop-Location
}
$native = (Resolve-Path -LiteralPath $NativePayloadRoot).Path
$requiredNativeFiles = @(
    "Pane.Native.dll",
    "NativeCapture/ScreenCapture.exe",
    "NativeOcr/ImageReader.exe",
    "TrafficService/Pane.TrafficSetup.exe",
    "TrafficService/Pane.TrafficService-x64-preview.zip",
    "TrafficService/Pane.TrafficService-x64-preview.zip.manifest.json",
    "DictionaryData/Pane-ECDICT-v1.zip",
    "DictionaryData/Pane-ECDICT-v1.zip.sha256"
)
foreach ($name in $requiredNativeFiles) {
    if (!(Test-Path -LiteralPath (Join-Path $native $name) -PathType Leaf)) {
        throw "The staged native payload is missing $name"
    }
}

$traffic = Join-Path $native 'TrafficService'
$trafficArchive = Join-Path $traffic 'Pane.TrafficService-x64-preview.zip'
$trafficManifest = Get-Content -LiteralPath "$trafficArchive.manifest.json" -Raw | ConvertFrom-Json
$trafficHash = (Get-FileHash -LiteralPath $trafficArchive -Algorithm SHA256).Hash.ToLowerInvariant()
if ($trafficManifest.archive -cne (Split-Path $trafficArchive -Leaf) -or $trafficManifest.sha256 -ine $trafficHash) {
    throw 'The traffic archive does not match its manifest.'
}
$helper = Join-Path $traffic 'Pane.TrafficSetup.exe'
$embedded = & $helper --verify-payload
if ($LASTEXITCODE -ne 0) { throw "The traffic helper rejected its embedded payload (exit $LASTEXITCODE)." }
if ($embedded -cne "payloadSha256=$trafficHash") {
    throw 'The traffic helper embeds a different archive than the staged ZIP.'
}

if (-not $NoBuild) {
    Push-Location $root
    try {
        & cargo build --release --locked -p spark233 --target-dir $target
        if ($LASTEXITCODE -ne 0) { throw "Cargo release build failed" }
    } finally {
        Pop-Location
    }
}

New-Item -ItemType Directory -Force -Path $out | Out-Null
Copy-Item -LiteralPath (Join-Path $target "release/spark233.exe") -Destination $out -Force
foreach ($component in @("Pane.Native.dll", "NativeCapture", "NativeOcr", "TrafficService", "DictionaryData")) {
    Copy-Item -LiteralPath (Join-Path $native $component) -Destination $out -Recurse -Force
}
foreach ($doc in @("LICENSE", "LICENSE-EXCEPTION.md", "THIRD_PARTY_NOTICES.md")) {
    $srcDoc = Join-Path $root $doc
    if (Test-Path $srcDoc) { Copy-Item $srcDoc (Join-Path $out $doc) -Force }
}

$notices = Join-Path $out "ThirdParty"
New-Item -ItemType Directory -Force -Path $notices | Out-Null
Get-ChildItem -LiteralPath (Join-Path $root "licenses") -File | Copy-Item -Destination $notices -Force

$accesskitNotices = Join-Path $notices "AccessKit"
New-Item -ItemType Directory -Force -Path $accesskitNotices | Out-Null
Get-ChildItem -LiteralPath (Join-Path $crate "vendor/accesskit_windows") -Filter "LICENSE*" -File | Copy-Item -Destination $accesskitNotices -Force

$manifest = Join-Path $out "SHA256SUMS.txt"
$sums = Get-ChildItem -LiteralPath $out -File -Recurse | Where-Object { $_.FullName -ne $manifest } | Sort-Object FullName | ForEach-Object {
    $hash = (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $relative = $_.FullName.Substring($out.Length + 1).Replace('\', '/')
    "$hash  $relative"
}
Set-Content -LiteralPath $manifest -Value $sums -Encoding UTF8
Write-Host "Packaged portable spark233 bundle to $out"

<#
.SYNOPSIS
Packages the NativeAOT Windows publish output of rsterm into a clean portable zip
and moves debug symbols (.pdb) into a separate symbols/ archive.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$PublishDir,
    [Parameter(Mandatory = $true)]
    [string]$OutputDir,
    [string]$Rid = 'win-x64',
    [string]$Version = '',
    [string]$Tag = ''
)

$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content -LiteralPath (Join-Path $repoRoot 'Cargo.toml') -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw 'Could not determine workspace version from Cargo.toml'
    }
}
$Version = $Version.TrimStart('v')
if ([string]::IsNullOrWhiteSpace($Tag)) {
    $Tag = "v$Version"
}

$platformName = switch ($Rid) {
    'win-x64'   { 'windows-x64' }
    'win-arm64' { 'windows-arm64' }
    default     { $Rid }
}

$resolvedPublish = (Resolve-Path -LiteralPath $PublishDir).Path
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$resolvedOutput = (Resolve-Path -LiteralPath $OutputDir).Path
$symbolsDir = Join-Path $resolvedOutput 'symbols'

$exePath = Join-Path $resolvedPublish 'rsterm.exe'
if (-not (Test-Path -LiteralPath $exePath)) {
    throw "Expected published binary at $exePath"
}

$forbiddenShared = Join-Path $resolvedPublish 'rsterm_ffi.dll'
if (Test-Path -LiteralPath $forbiddenShared) {
    throw "Found unexpected dynamic $forbiddenShared in static NativeAOT publish output."
}

$stageRoot = Join-Path ([IO.Path]::GetTempPath()) "rsterm-pkg-$([guid]::NewGuid().ToString('N'))"
$appStage = Join-Path $stageRoot "rsterm-$Tag-$platformName"
$symStage = Join-Path $stageRoot "rsterm-$Tag-$platformName-symbols"
New-Item -ItemType Directory -Force -Path $appStage, $symStage | Out-Null

try {
    $symbolCount = 0
    foreach ($file in Get-ChildItem -LiteralPath $resolvedPublish -File) {
        if ($file.Extension -in @('.pdb', '.dbg', '.map')) {
            Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $symStage $file.Name) -Force
            $symbolCount++
        } else {
            Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $appStage $file.Name) -Force
        }
    }

    $portableZip = Join-Path $resolvedOutput "rsterm-$Tag-$platformName.zip"
    if (Test-Path -LiteralPath $portableZip) { Remove-Item -LiteralPath $portableZip -Force }
    Compress-Archive -Path (Join-Path $appStage '*') -DestinationPath $portableZip -CompressionLevel Optimal -Force

    if ($symbolCount -gt 0) {
        New-Item -ItemType Directory -Force -Path $symbolsDir | Out-Null
        $symbolsZip = Join-Path $symbolsDir "rsterm-$Tag-$platformName-symbols.zip"
        if (Test-Path -LiteralPath $symbolsZip) { Remove-Item -LiteralPath $symbolsZip -Force }
        Compress-Archive -Path (Join-Path $symStage '*') -DestinationPath $symbolsZip -CompressionLevel Optimal -Force
    }

    $runtimeFiles = Get-ChildItem -LiteralPath $appStage -File | Sort-Object Length -Descending
    $totalBytes = ($runtimeFiles | Measure-Object -Property Length -Sum).Sum
    $zipBytes = (Get-Item -LiteralPath $portableZip).Length

    Write-Output "=== Portable Package Contents ($platformName / $Tag) ==="
    $runtimeFiles | Select-Object Name, @{ Name = 'SizeMB'; Expression = { [Math]::Round($_.Length / 1MB, 2) } }, Length | Format-Table -AutoSize
    Write-Output ("Total uncompressed: {0:N2} MB ({1:N0} bytes)" -f ($totalBytes / 1MB), $totalBytes)
    Write-Output ("Portable zip:       {0:N2} MB ({1:N0} bytes) -> {2}" -f ($zipBytes / 1MB), $zipBytes, $portableZip)
    if ($symbolCount -gt 0) {
        $symZipBytes = (Get-Item -LiteralPath $symbolsZip).Length
        Write-Output ("Symbols zip:        {0:N2} MB ({1:N0} bytes) ($symbolCount files) -> {2}" -f ($symZipBytes / 1MB), $symZipBytes, $symbolsZip)
    }
} finally {
    if (Test-Path -LiteralPath $stageRoot) {
        Remove-Item -LiteralPath $stageRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

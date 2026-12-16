<#
.SYNOPSIS
Packages the NativeAOT Windows publish output of rsterm into a clean portable zip
and moves debug symbols (.pdb) into a separate symbols zip.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$PublishDir,
    [Parameter(Mandatory = $true)]
    [string]$OutputDir,
    [string]$Rid = 'win-x64',
    [string]$Version = '0.1.0'
)

$ErrorActionPreference = 'Stop'

$resolvedPublish = (Resolve-Path -LiteralPath $PublishDir).Path
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$resolvedOutput = (Resolve-Path -LiteralPath $OutputDir).Path

$exePath = Join-Path $resolvedPublish 'rsterm.exe'
if (-not (Test-Path -LiteralPath $exePath)) {
    throw "Expected published binary at $exePath"
}

$forbiddenShared = Join-Path $resolvedPublish 'rsterm_ffi.dll'
if (Test-Path -LiteralPath $forbiddenShared) {
    throw "Found unexpected dynamic $forbiddenShared in static NativeAOT publish output."
}

$stageRoot = Join-Path ([IO.Path]::GetTempPath()) "rsterm-pkg-$([guid]::NewGuid().ToString('N'))"
$appStage = Join-Path $stageRoot "rsterm-$Version-$Rid"
$symStage = Join-Path $stageRoot "rsterm-$Version-$Rid-symbols"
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

    $portableZip = Join-Path $resolvedOutput "rsterm-$Version-$Rid.zip"
    if (Test-Path -LiteralPath $portableZip) { Remove-Item -LiteralPath $portableZip -Force }
    Compress-Archive -Path (Join-Path $appStage '*') -DestinationPath $portableZip -CompressionLevel Optimal -Force

    if ($symbolCount -gt 0) {
        $symbolsZip = Join-Path $resolvedOutput "rsterm-$Version-$Rid-symbols.zip"
        if (Test-Path -LiteralPath $symbolsZip) { Remove-Item -LiteralPath $symbolsZip -Force }
        Compress-Archive -Path (Join-Path $symStage '*') -DestinationPath $symbolsZip -CompressionLevel Optimal -Force
    }

    $runtimeFiles = Get-ChildItem -LiteralPath $appStage -File | Sort-Object Length -Descending
    $totalBytes = ($runtimeFiles | Measure-Object -Property Length -Sum).Sum
    $zipBytes = (Get-Item -LiteralPath $portableZip).Length

    Write-Output "=== Portable Package Contents ($Rid) ==="
    $runtimeFiles | Select-Object Name, @{ Name = 'SizeMB'; Expression = { [Math]::Round($_.Length / 1MB, 2) } }, Length | Format-Table -AutoSize
    Write-Output ("Total uncompressed: {0:N2} MB ({1:N0} bytes)" -f ($totalBytes / 1MB), $totalBytes)
    Write-Output ("Portable zip:       {0:N2} MB ({1:N0} bytes) -> {2}" -f ($zipBytes / 1MB), $zipBytes, $portableZip)
    if ($symbolCount -gt 0) {
        $symZipBytes = (Get-Item -LiteralPath (Join-Path $resolvedOutput "rsterm-$Version-$Rid-symbols.zip")).Length
        Write-Output ("Symbols zip:        {0:N2} MB ({1:N0} bytes) ($symbolCount files)" -f ($symZipBytes / 1MB), $symZipBytes)
    }
} finally {
    if (Test-Path -LiteralPath $stageRoot) {
        Remove-Item -LiteralPath $stageRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

#Requires -Version 5.1
<#
.SYNOPSIS
    Regenerates crates/winget/src/com/bindings.rs from the pinned winget WinMD.

.DESCRIPTION
    The WinMD is pinned to NuGet package Microsoft.WindowsPackageManager.ComInterop 1.29.380.
    If the WinMD is missing (or -ForceDownload is passed), the script downloads the pinned
    .nupkg, verifies its SHA-256, extracts the WinMD/NOTICE/nuspec into
    crates/winget/third_party/, and then runs the standalone generator in tools/winget-bindgen
    (windows-bindgen 0.104.0, --locked).

    No .NET SDK, Windows SDK, or installed windows-bindgen binary is required; only Rust/Cargo
    and network access when the pinned WinMD has to be re-downloaded.

.EXAMPLE
    pwsh scripts/gen-winget-bindings.ps1

.EXAMPLE
    pwsh scripts/gen-winget-bindings.ps1 -ForceDownload
#>
[CmdletBinding()]
param(
    [switch]$ForceDownload
)

$ErrorActionPreference = 'Stop'

$packageId = 'Microsoft.WindowsPackageManager.ComInterop'
$packageVersion = '1.29.380'
$nupkgUrl = "https://api.nuget.org/v3-flatcontainer/microsoft.windowspackagemanager.cominterop/$packageVersion/microsoft.windowspackagemanager.cominterop.$packageVersion.nupkg"
$nupkgSha256 = '09656D66CF4F5D101EA4ED3FEDB0733CA76FA224DFE6AD758BE247903E9DE696'
$winmdSha256 = 'b101a7a50b4698af369a57ec4cfbcd2df934333e2b4b8fe4ba27968f3faf7d69'
$winmdFileName = 'Microsoft.Management.Deployment.winmd'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$thirdPartyDir = Join-Path $repoRoot "crates\winget\third_party\microsoft.windowspackagemanager.cominterop.$packageVersion"
$winmdPath = Join-Path $thirdPartyDir $winmdFileName

function Get-Sha256Hex {
    param([Parameter(Mandatory = $true)][string]$Path)
    (Get-FileHash -Path $Path -Algorithm SHA256).Hash
}

if ($ForceDownload -or -not (Test-Path -LiteralPath $winmdPath -PathType Leaf)) {
    $downloadDir = Join-Path $repoRoot 'target\winget-bindgen\download'
    New-Item -ItemType Directory -Force -Path $downloadDir | Out-Null
    New-Item -ItemType Directory -Force -Path $thirdPartyDir | Out-Null
    $nupkgPath = Join-Path $downloadDir "microsoft.windowspackagemanager.cominterop.$packageVersion.nupkg"

    Write-Host "Downloading $nupkgUrl"
    Invoke-WebRequest -Uri $nupkgUrl -OutFile $nupkgPath -UseBasicParsing

    $actualNupkgSha = Get-Sha256Hex -Path $nupkgPath
    if ($actualNupkgSha -ne $nupkgSha256) {
        throw "nupkg SHA-256 mismatch: expected $nupkgSha256, got $actualNupkgSha"
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($nupkgPath)
    try {
        $entries = @{
            "lib/uap10.0/$winmdFileName" = $winmdFileName
            'NOTICE.txt'                 = 'NOTICE.txt'
            "$packageId.nuspec"          = "$packageId.nuspec"
        }
        foreach ($entryName in $entries.Keys) {
            $entry = $zip.GetEntry($entryName)
            if ($null -eq $entry) {
                throw "Entry '$entryName' is missing from the nupkg"
            }
            $destination = Join-Path $thirdPartyDir $entries[$entryName]
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $destination, $true)
        }
    }
    finally {
        $zip.Dispose()
    }
}

if (-not (Test-Path -LiteralPath $winmdPath -PathType Leaf)) {
    throw "Pinned WinMD not found: $winmdPath"
}
$actualWinmdSha = Get-Sha256Hex -Path $winmdPath
if ($actualWinmdSha -ne $winmdSha256) {
    throw "WinMD SHA-256 mismatch for ${winmdPath}: expected $winmdSha256, got $actualWinmdSha (use -ForceDownload to restore the pinned copy)"
}

Push-Location $repoRoot
try {
    # Keep the generator's build artifacts inside the repository's git-ignored target directory.
    & cargo run --manifest-path 'tools\winget-bindgen\Cargo.toml' --locked --target-dir 'target\winget-bindgen-tool'
    if ($LASTEXITCODE -ne 0) {
        throw "winget-bindgen failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}

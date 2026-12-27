[CmdletBinding()]
param(
    [ValidateSet("auto", "go", "wasm", "core-ai", "core-container", "epic")]
    [string]$Edition = "auto",
    [string]$Version = "latest",
    [string]$Repo = $(if ($env:ENO_REPO) { $env:ENO_REPO } else { "eno-sh/enojs" }),
    [string]$InstallDir = $(if ($env:ENO_INSTALL) { Join-Path $env:ENO_INSTALL "bin" } else { Join-Path $env:USERPROFILE ".eno\bin" })
)

$ErrorActionPreference = "Stop"

$rawArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToUpperInvariant()
switch ($rawArch) {
    "X64" { $arch = "x86_64" }
    "ARM64" { $arch = "aarch64" }
    "X86" { $arch = "x86" }
    default { throw "Unsupported Windows architecture: $rawArch" }
}

if ($Version -eq "latest") {
    $rel = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ "User-Agent" = "eno-installer" }
    $tag = $rel.tag_name
} else {
    $tag = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
}
$ver = $tag.TrimStart("v")
$baseUrl = "https://github.com/$Repo/releases/download/$tag"

$tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("eno-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

try {
    $sumsPath = Join-Path $tmpDir "SHA256SUMS.txt"
    Invoke-WebRequest -Uri "$baseUrl/SHA256SUMS.txt" -OutFile $sumsPath -UseBasicParsing
    $sums = @{}
    foreach ($line in Get-Content $sumsPath) {
        if ($line -match '^([0-9a-fA-F]{64})\s+(.+)$') {
            $sums[$Matches[2].Trim()] = $Matches[1].ToLowerInvariant()
        }
    }

    $editionOrder = if ($Edition -eq "auto") { @("go", "wasm", "core-ai", "core-container", "epic") } else { @($Edition) }
    $assetName = $null
    $selectedEdition = $null
    foreach ($ed in $editionOrder) {
        $candidates = @(
            "eno-$ver-$ed-windows-$arch.zip",
            "eno-$ver-$ed-experimental-windows-$arch.zip",
            "eno-$ver-$ed-windows-$arch.exe",
            "eno-$ver-$ed-experimental-windows-$arch.exe"
        )
        $found = $candidates | Where-Object { $sums.ContainsKey($_) } | Select-Object -First 1
        if ($found) {
            $assetName = $found
            $selectedEdition = $ed
            break
        }
    }
    if (-not $assetName) {
        if ($Edition -eq "auto") {
            throw "No release asset found for any edition on windows-$arch in $tag."
        }
        throw "No release asset found for edition=$Edition, windows-$arch in $tag."
    }

    $downloadPath = Join-Path $tmpDir $assetName
    Write-Host "Downloading $baseUrl/$assetName..."
    Invoke-WebRequest -Uri "$baseUrl/$assetName" -OutFile $downloadPath -UseBasicParsing

    $actualHash = (Get-FileHash -Path $downloadPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $expectedHash = $sums[$assetName]
    if ($actualHash -ne $expectedHash) {
        throw "SHA256 mismatch for $assetName! Expected $expectedHash, got $actualHash"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    if ($assetName.EndsWith(".zip")) {
        Expand-Archive -Path $downloadPath -DestinationPath $InstallDir -Force
    } else {
        Copy-Item -Path $downloadPath -Destination (Join-Path $InstallDir "eno.exe") -Force
    }
    Copy-Item -Path (Join-Path $InstallDir "eno.exe") -Destination (Join-Path $InstallDir "enojs.exe") -Force

    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $parts = if ($userPath) { $userPath.Split(";") | Where-Object { $_ } } else { @() }
    if ($parts -notcontains $InstallDir) {
        $regKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
        $rawPath = if ($regKey) { $regKey.GetValue("Path", "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) } else { $userPath }
        $rawParts = if ($rawPath) { $rawPath.Split(";") | Where-Object { $_ } } else { @() }
        $newRawPath = (($rawParts + $InstallDir) -join ";")
        if ($regKey) {
            $valKind = try { $regKey.GetValueKind("Path") } catch { [Microsoft.Win32.RegistryValueKind]::ExpandString }
            $regKey.SetValue("Path", $newRawPath, $valKind)
            $regKey.Close()
        } else {
            [Environment]::SetEnvironmentVariable("Path", $newRawPath, "User")
        }
        $env:Path = "$InstallDir;$env:Path"
        Write-Host "Added $InstallDir to your User PATH (restart terminal if needed)."
    }

    Write-Host "Installed Eno ($selectedEdition, $tag) as eno.exe and enojs.exe in $InstallDir."
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmpDir
}

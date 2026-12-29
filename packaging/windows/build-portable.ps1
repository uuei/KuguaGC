param(
    [string]$TargetDir = "target\x86_64-pc-windows-msvc\release",
    [string]$Version = "1.1.0"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$ResolvedTarget = if ([System.IO.Path]::IsPathRooted($TargetDir)) {
    $TargetDir
} else {
    Join-Path $RepoRoot $TargetDir
}
$DistDir = Join-Path $RepoRoot "dist"
$StageDir = Join-Path $DistDir "UueiPulse-$Version-portable-x64"
$ZipPath = Join-Path $DistDir "UueiPulse-$Version-portable-x64.zip"

if (Test-Path $StageDir) { Remove-Item $StageDir -Recurse -Force }
New-Item -ItemType Directory -Force -Path (Join-Path $StageDir "assets\rules") | Out-Null

Copy-Item (Join-Path $ResolvedTarget "UueiPulse.exe") $StageDir
Copy-Item (Join-Path $ResolvedTarget "UueiPulseService.exe") $StageDir
Copy-Item (Join-Path $ResolvedTarget "uuei-pulse.exe") $StageDir
foreach ($doc in @("LICENSE-MIT", "LICENSE-APACHE", "README.md", "README.zh-CN.md")) {
    Copy-Item (Join-Path $RepoRoot $doc) $StageDir
}
Copy-Item (Join-Path $RepoRoot "assets\rules\*") (Join-Path $StageDir "assets\rules")
New-Item -ItemType File -Force -Path (Join-Path $StageDir ".portable") | Out-Null

if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $StageDir,
    $ZipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $false
)
$Hash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
"$Hash  $(Split-Path $ZipPath -Leaf)" | Out-File -Encoding ascii -NoNewline "$ZipPath.sha256"
"`n" | Out-File -Encoding ascii -Append -NoNewline "$ZipPath.sha256"
Write-Host "Packaged $ZipPath (SHA256: $Hash)"

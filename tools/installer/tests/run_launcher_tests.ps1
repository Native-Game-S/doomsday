<#
.SYNOPSIS
Standalone build and regression test runner for the open-source doomsday launcher UI shell.

.DESCRIPTION
Compiles the public launcher UI shell (tools/installer/Program.cs, LauncherDirectionH.cs,
NvProfile.cs, app.manifest) with /warnaserror+ and /define:GITHUB_RELEASE, then builds and
runs the standalone LauncherRegressionTests suite into an isolated temporary directory.
#>
param(
    [string]$OutDir = ""
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$installerDir = Split-Path -Parent $PSScriptRoot
$csc = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$wpfDir = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\WPF'
if (!(Test-Path -LiteralPath $csc)) { throw "Missing .NET Framework 4.8 compiler: $csc" }
if (!(Test-Path -LiteralPath (Join-Path $wpfDir 'PresentationFramework.dll'))) {
    throw "Missing .NET Framework 4.8 WPF assemblies: $wpfDir"
}

$cleanup = $false
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path ([IO.Path]::GetTempPath()) ("doomsday_launcher_public_test_" + [Guid]::NewGuid().ToString('N'))
    $cleanup = $true
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

try {
    $guiExe = Join-Path $OutDir 'doomsday启动器.exe'
    Write-Output "=== [1/3] Building public launcher UI shell (/warnaserror+ /define:GITHUB_RELEASE) ==="
    & $csc /nologo /warnaserror+ /define:GITHUB_RELEASE /target:winexe /platform:x64 /optimize+ /debug- /utf8output `
        "/win32manifest:$(Join-Path $installerDir 'app.manifest')" `
        "/r:$(Join-Path $wpfDir 'PresentationFramework.dll')" `
        "/r:$(Join-Path $wpfDir 'PresentationCore.dll')" `
        "/r:$(Join-Path $wpfDir 'WindowsBase.dll')" `
        /r:System.Xaml.dll `
        /r:System.Windows.Forms.dll /r:System.Drawing.dll `
        /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll `
        "/out:$guiExe" `
        (Join-Path $installerDir 'Program.cs') `
        (Join-Path $installerDir 'LauncherDirectionH.cs') `
        (Join-Path $installerDir 'NvProfile.cs')
    if ($LASTEXITCODE -ne 0) { throw "Launcher UI shell csc build failed (exit $LASTEXITCODE)" }
    $guiSize = (Get-Item -LiteralPath $guiExe).Length
    $guiHash = (Get-FileHash -LiteralPath $guiExe -Algorithm SHA256).Hash
    Write-Output "PASS csc build: $guiExe ($guiSize bytes, SHA-256=$guiHash)"

    $regExe = Join-Path $OutDir 'LauncherRegressionTests.exe'
    Write-Output "=== [2/3] Building standalone LauncherRegressionTests (/warnaserror+ /define:GITHUB_RELEASE) ==="
    & $csc /nologo /warnaserror+ /define:GITHUB_RELEASE /target:exe /platform:x64 /optimize+ /debug- /utf8output `
        /main:GTA6Launcher.LauncherRegressionTests `
        "/r:$(Join-Path $wpfDir 'PresentationFramework.dll')" `
        "/r:$(Join-Path $wpfDir 'PresentationCore.dll')" `
        "/r:$(Join-Path $wpfDir 'WindowsBase.dll')" `
        /r:System.Xaml.dll `
        /r:System.Windows.Forms.dll /r:System.Drawing.dll `
        /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll `
        "/out:$regExe" `
        (Join-Path $installerDir 'tests\LauncherRegressionTests.cs') `
        (Join-Path $installerDir 'Program.cs') `
        (Join-Path $installerDir 'LauncherDirectionH.cs') `
        (Join-Path $installerDir 'NvProfile.cs')
    if ($LASTEXITCODE -ne 0) { throw "LauncherRegressionTests csc build failed (exit $LASTEXITCODE)" }

    $workDir = Join-Path $OutDir 'work'
    New-Item -ItemType Directory -Force -Path $workDir | Out-Null
    Write-Output "=== [3/3] Running standalone LauncherRegressionTests ==="
    & $regExe --work-dir $workDir
    if ($LASTEXITCODE -ne 0) { throw "LauncherRegressionTests failed (exit $LASTEXITCODE)" }
    Write-Output "=== PUBLIC LAUNCHER UI SHELL BUILD & TESTS PASSED ==="
} finally {
    if ($cleanup -and (Test-Path -LiteralPath $OutDir)) {
        Remove-Item -LiteralPath $OutDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

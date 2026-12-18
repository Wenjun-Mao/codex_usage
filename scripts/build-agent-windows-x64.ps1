using namespace System.Runtime.InteropServices

$ErrorActionPreference = "Stop"

if (
    -not [RuntimeInformation]::IsOSPlatform([OSPlatform]::Windows) -or
    [RuntimeInformation]::ProcessArchitecture -ne [Architecture]::X64
) {
    throw "This script requires Windows x64."
}

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
. (Join-Path $PSScriptRoot "windows-build-toolchain.ps1")
$snapshot = [Environment]::GetEnvironmentVariables("Process")
Push-Location $repoRoot
try {
    & (Join-Path $PSScriptRoot "test-windows-build-toolchain.ps1")
    if ($LASTEXITCODE -ne 0) { throw "Windows toolchain preflight failed" }
    Import-WindowsX64Toolchain
    uv run --locked python scripts/build_native_agent.py win32-x64
    if ($LASTEXITCODE -ne 0) { throw "Native collector build or verification failed" }
}
finally {
    Restore-WindowsBuildEnvironment $snapshot
    Pop-Location
}
